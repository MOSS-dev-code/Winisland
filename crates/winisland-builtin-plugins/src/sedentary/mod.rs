// Modified by MOSS-dev-code, 2026-12;
mod locale;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use winisland_plugin_api::sdk::{CallbackResource, Error, Host, SettingsControl, SettingsResource};
use winisland_plugin_api::*;

use crate::json::{self, Json};

use self::locale::Text;

pub const ID: &str = "winisland-sedentary";

const STORE_KEY: &str = "sedentary-settings-v1";
const TICK_MS: u64 = 1000;
const MAX_TICK_GAP_MS: u64 = 5000;
const INTERVAL_RANGE: (u32, u32) = (1, 180);
const BREAK_RANGE: (u32, u32) = (1, 30);
const DEFAULT_INTERVAL_MINUTES: u32 = 45;
const DEFAULT_BREAK_MINUTES: u32 = 5;
const ASSISTANT_TOOL: &str = "sedentary_reminder";
const ASSISTANT_DESCRIPTION: &str = "Read or change WinIsland's sedentary reminder. status reports whether it is enabled, the reminder interval, the break threshold and continuous computer use. enable and disable switch it on or off. configure changes interval_minutes (1-180), break_minutes (how long keyboard and mouse must stay idle to count as a break, 1-30) or enabled. reset restarts the current continuous-use timer.";
const ASSISTANT_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "action": {
      "type": "string",
      "enum": ["status", "enable", "disable", "configure", "reset"],
      "description": "The sedentary reminder operation to perform."
    },
    "enabled": {"type": "boolean"},
    "interval_minutes": {"type": "integer", "minimum": 1, "maximum": 180},
    "break_minutes": {"type": "integer", "minimum": 1, "maximum": 30}
  },
  "required": ["action"],
  "additionalProperties": false
}"#;

pub fn descriptor() -> PluginDescriptorV2 {
    PluginDescriptorV2 {
        struct_size: std::mem::size_of::<PluginDescriptorV2>() as u32,
        abi_version: ABI_VERSION_2,
        capabilities: CAP_EVENTS
            | CAP_SYSTEM
            | CAP_STORE
            | CAP_NOTIFY
            | CAP_SETTINGS
            | CAP_ASSISTANT,
        metadata: PluginMetadataC::new(
            ID,
            "Sedentary reminder",
            env!("CARGO_PKG_VERSION"),
            "WinIsland",
            "Reminds you to stand up after continuous computer use.",
        ),
        create: Some(create),
        shutdown: Some(shutdown),
        destroy: Some(destroy),
        on_tick: None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Saved {
    enabled: bool,
    interval_minutes: u32,
    break_minutes: u32,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_minutes: DEFAULT_INTERVAL_MINUTES,
            break_minutes: DEFAULT_BREAK_MINUTES,
        }
    }
}

impl Saved {
    fn valid(&self) -> bool {
        in_range(self.interval_minutes, INTERVAL_RANGE) && in_range(self.break_minutes, BREAK_RANGE)
    }

    fn encode(&self) -> String {
        format!(
            "enabled={}\ninterval_minutes={}\nbreak_minutes={}\n",
            u8::from(self.enabled),
            self.interval_minutes,
            self.break_minutes,
        )
    }

    fn decode(text: &str) -> Option<Self> {
        let mut saved = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "enabled" => {
                    saved.enabled = match value {
                        "1" | "true" => true,
                        "0" | "false" => false,
                        _ => return None,
                    }
                }
                "interval_minutes" => saved.interval_minutes = value.parse().ok()?,
                "break_minutes" => saved.break_minutes = value.parse().ok()?,
                _ => {}
            }
        }
        saved.valid().then_some(saved)
    }
}

fn in_range(value: u32, (minimum, maximum): (u32, u32)) -> bool {
    (minimum..=maximum).contains(&value)
}

fn parse_minutes(value: &str, range: (u32, u32)) -> Result<u32, String> {
    let number = value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or("Invalid sedentary reminder setting")?
        .round();
    if number < f64::from(range.0) || number > f64::from(range.1) {
        return Err("Sedentary reminder setting is out of range".into());
    }
    Ok(number as u32)
}

struct State {
    saved: Saved,
    language: String,
    continuous_ms: u64,
    last_tick: Option<Instant>,
    last_summary_minutes: u64,
    idle_missing: bool,
}

struct Context {
    host: Host,
    state: Mutex<State>,
    settings_dirty: AtomicBool,
    settings_page: Mutex<Option<SettingsResource>>,
}

impl Context {
    fn mark_settings_dirty(&self) {
        self.settings_dirty.store(true, Ordering::Release);
    }

    fn refresh_settings_page_if_dirty(&self) {
        if !self.settings_dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let (title, controls) = match self.state.lock() {
            Ok(state) => (
                locale::text(&state.language).title.to_owned(),
                settings_controls(
                    &state.saved,
                    state.continuous_ms / 60_000,
                    locale::text(&state.language),
                ),
            ),
            Err(_) => return,
        };
        let Ok(mut slot) = self.settings_page.lock() else {
            return;
        };
        if let Some(page) = slot.as_mut()
            && let Err(error) = page.update(&title, &controls)
        {
            self.host
                .log()
                .write(2, &format!("Sedentary settings update failed: {error}"));
            self.settings_dirty.store(true, Ordering::Release);
        }
    }

    fn poll(&self) {
        let now = Instant::now();
        let language = self
            .host
            .system()
            .ok()
            .and_then(|system| system.current_language().ok());
        let idle = self
            .host
            .system()
            .ok()
            .and_then(|system| system.input_idle_ms().ok().flatten());
        let mut alert = None;
        let mut became_unavailable = false;
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            let delta_ms = state
                .last_tick
                .map(|last| {
                    u64::try_from(now.saturating_duration_since(last).as_millis())
                        .unwrap_or(u64::MAX)
                        .min(MAX_TICK_GAP_MS)
                })
                .unwrap_or(0);
            state.last_tick = Some(now);
            if let Some(language) = language
                && state.language != language
            {
                state.language = language;
                self.mark_settings_dirty();
            }
            if let Some(idle) = idle {
                state.idle_missing = false;
                if state.saved.enabled {
                    let interval_ms =
                        u64::from(state.saved.interval_minutes).saturating_mul(60_000);
                    let break_ms = u64::from(state.saved.break_minutes).saturating_mul(60_000);
                    if idle >= break_ms {
                        state.continuous_ms = 0;
                    } else {
                        state.continuous_ms = state.continuous_ms.saturating_add(delta_ms);
                        if state.continuous_ms >= interval_ms {
                            let text = locale::text(&state.language);
                            alert = Some((text.title.to_owned(), text.reminder_title.to_owned()));
                            state.continuous_ms = 0;
                        }
                    }
                } else {
                    state.continuous_ms = 0;
                }
            } else {
                state.continuous_ms = 0;
                if !state.idle_missing {
                    state.idle_missing = true;
                    became_unavailable = true;
                }
            }
            let minutes = state.continuous_ms / 60_000;
            if minutes != state.last_summary_minutes {
                state.last_summary_minutes = minutes;
                self.mark_settings_dirty();
            }
        }
        if became_unavailable {
            self.host
                .log()
                .write(2, "Sedentary reminder cannot read system idle time");
        }
        if let Some((title, body)) = alert {
            match self.host.notification() {
                Ok(notification) => {
                    if let Err(error) = notification.alert(&title, &body, locale::icon_path()) {
                        self.host
                            .log()
                            .write(2, &format!("Sedentary reminder alert failed: {error}"));
                    }
                }
                Err(error) => self
                    .host
                    .log()
                    .write(2, &format!("Sedentary notification unavailable: {error}")),
            }
            self.mark_settings_dirty();
        }
        self.refresh_settings_page_if_dirty();
    }
}

fn settings_controls(saved: &Saved, continuous_minutes: u64, text: &Text) -> Vec<SettingsControl> {
    vec![
        SettingsControl::Section(text.title.to_owned()),
        SettingsControl::GroupStart,
        SettingsControl::Label(locale::fill(
            text.settings_summary,
            &continuous_minutes.to_string(),
        )),
        SettingsControl::Switch {
            key: "enabled".into(),
            label: text.settings_enabled.into(),
            value: saved.enabled,
            enabled: true,
        },
        SettingsControl::Stepper {
            key: "interval_minutes".into(),
            label: text.settings_interval.into(),
            value: f64::from(saved.interval_minutes),
            minimum: f64::from(INTERVAL_RANGE.0),
            maximum: f64::from(INTERVAL_RANGE.1),
            step: 5.0,
            enabled: true,
        },
        SettingsControl::Label(text.settings_interval_note.into()),
        SettingsControl::Stepper {
            key: "break_minutes".into(),
            label: text.settings_break.into(),
            value: f64::from(saved.break_minutes),
            minimum: f64::from(BREAK_RANGE.0),
            maximum: f64::from(BREAK_RANGE.1),
            step: 1.0,
            enabled: true,
        },
        SettingsControl::Label(text.settings_break_note.into()),
        SettingsControl::Button {
            key: "reset_timer".into(),
            label: text.settings_reset.into(),
            button: text.settings_reset_button.into(),
            enabled: true,
        },
        SettingsControl::GroupEnd,
    ]
}

fn persist(host: &Host, saved: &Saved) -> Result<(), String> {
    host.store()
        .map_err(|error| error.to_string())?
        .set(STORE_KEY, saved.encode().as_bytes())
        .map_err(|error| error.to_string())
}

fn handle_settings_change(ctx: &Context, key: &str, value: &str) -> Result<(), String> {
    let mut state = ctx
        .state
        .lock()
        .map_err(|_| "Sedentary reminder state is unavailable".to_owned())?;
    if key == "reset_timer" {
        state.continuous_ms = 0;
        state.last_tick = Some(Instant::now());
        state.last_summary_minutes = 0;
        drop(state);
        ctx.mark_settings_dirty();
        return Ok(());
    }
    let mut next = state.saved.clone();
    match key {
        "enabled" => {
            next.enabled = match value {
                "true" => true,
                "false" => false,
                _ => return Err("Invalid sedentary reminder switch value".into()),
            }
        }
        "interval_minutes" => next.interval_minutes = parse_minutes(value, INTERVAL_RANGE)?,
        "break_minutes" => next.break_minutes = parse_minutes(value, BREAK_RANGE)?,
        _ => return Err("Unknown sedentary reminder setting".into()),
    }
    if !next.valid() {
        return Err("Sedentary reminder setting is out of range".into());
    }
    persist(&ctx.host, &next)?;
    state.saved = next;
    state.continuous_ms = 0;
    state.last_tick = Some(Instant::now());
    state.last_summary_minutes = 0;
    drop(state);
    ctx.mark_settings_dirty();
    Ok(())
}

fn assistant_status(state: &State) -> String {
    format!(
        "\"enabled\":{},\"interval_minutes\":{},\"break_minutes\":{},\"continuous_minutes\":{},\"continuous_seconds\":{},\"idle_time_available\":{}",
        state.saved.enabled,
        state.saved.interval_minutes,
        state.saved.break_minutes,
        state.continuous_ms / 60_000,
        state.continuous_ms / 1000,
        !state.idle_missing,
    )
}

fn assistant_minutes(value: &Json, range: (u32, u32)) -> Result<u32, String> {
    let number = match value {
        Json::Number(number) => Some(*number),
        Json::String(text) => text.parse::<f64>().ok(),
        _ => None,
    }
    .filter(|value| value.is_finite())
    .ok_or("Sedentary reminder minutes must be a number")?
    .round();
    if number < f64::from(range.0) || number > f64::from(range.1) {
        return Err(format!(
            "Sedentary reminder minutes must be between {} and {}",
            range.0, range.1
        ));
    }
    Ok(number as u32)
}

fn assistant_switch(value: &Json) -> Option<bool> {
    value.as_bool().or_else(|| {
        value.as_str().and_then(|text| match text {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        })
    })
}

fn handle_assistant_tool(ctx: &Context, arguments: &str) -> Result<String, String> {
    let args = json::parse(arguments).map_err(|error| format!("Invalid arguments: {error}"))?;
    if !matches!(args, Json::Object(_)) {
        return Err("Tool arguments must be an object".into());
    }
    let action = args
        .get("action")
        .and_then(Json::as_str)
        .ok_or("Missing action")?;
    let mut state = ctx
        .state
        .lock()
        .map_err(|_| "Sedentary reminder state is unavailable".to_owned())?;
    let mut changed = false;
    match action {
        "status" => {}
        "reset" => {
            state.continuous_ms = 0;
            state.last_tick = Some(Instant::now());
            state.last_summary_minutes = 0;
            changed = true;
        }
        "enable" | "disable" | "configure" => {
            let mut next = state.saved.clone();
            let mut settings_changed = false;
            if action == "enable" {
                next.enabled = true;
                settings_changed = true;
            } else if action == "disable" {
                next.enabled = false;
                settings_changed = true;
            }
            if let Some(value) = args.get("enabled") {
                next.enabled = assistant_switch(value).ok_or("enabled must be true or false")?;
                settings_changed = true;
            }
            if let Some(value) = args.get("interval_minutes") {
                next.interval_minutes = assistant_minutes(value, INTERVAL_RANGE)?;
                settings_changed = true;
            }
            if let Some(value) = args.get("break_minutes") {
                next.break_minutes = assistant_minutes(value, BREAK_RANGE)?;
                settings_changed = true;
            }
            if !settings_changed {
                return Err("configure requires at least one sedentary reminder setting".into());
            }
            if !next.valid() {
                return Err("Sedentary reminder settings are out of range".into());
            }
            persist(&ctx.host, &next)?;
            state.saved = next;
            state.continuous_ms = 0;
            state.last_tick = Some(Instant::now());
            state.last_summary_minutes = 0;
            changed = true;
        }
        _ => return Err("Unknown sedentary reminder action".into()),
    }
    let result = format!(
        "{{\"action\":{},\"{}}}",
        json::string(action),
        assistant_status(&state)
    );
    drop(state);
    if changed {
        ctx.mark_settings_dirty();
        ctx.refresh_settings_page_if_dirty();
    }
    Ok(result)
}

struct Sedentary {
    context: Option<Arc<Context>>,
    callbacks: Vec<CallbackResource>,
}

impl Sedentary {
    fn new(host: Host) -> Result<Self, Error> {
        let language = host
            .system()
            .and_then(|system| system.current_language())
            .unwrap_or_else(|_| String::from("en_us"));
        let mut saved = Saved::default();
        if let Ok(store) = host.store()
            && let Ok(Some(bytes)) = store.get(STORE_KEY)
        {
            match std::str::from_utf8(&bytes) {
                Ok(text) => match Saved::decode(text) {
                    Some(value) => saved = value,
                    None => host
                        .log()
                        .write(2, "Cannot load sedentary reminder settings: invalid data"),
                },
                Err(_) => host
                    .log()
                    .write(2, "Cannot load sedentary reminder settings: not UTF-8"),
            }
        }
        let ctx = Arc::new(Context {
            host: host.clone(),
            state: Mutex::new(State {
                saved,
                language,
                continuous_ms: 0,
                last_tick: Some(Instant::now()),
                last_summary_minutes: 0,
                idle_missing: false,
            }),
            settings_dirty: AtomicBool::new(false),
            settings_page: Mutex::new(None),
        });
        if let Ok(settings) = host.settings() {
            let (title, controls) = match ctx.state.lock() {
                Ok(state) => (
                    locale::text(&state.language).title,
                    settings_controls(&state.saved, 0, locale::text(&state.language)),
                ),
                Err(_) => return Err(Error::Internal),
            };
            let weak: Weak<Context> = Arc::downgrade(&ctx);
            match settings.create_controls("sedentary", title, &controls, move |key, value| {
                match weak.upgrade() {
                    Some(ctx) => handle_settings_change(&ctx, key, value),
                    None => Err("Sedentary reminder is shutting down".into()),
                }
            }) {
                Ok(resource) => {
                    if let Ok(mut slot) = ctx.settings_page.lock() {
                        *slot = Some(resource);
                    }
                }
                Err(error) => {
                    host.log()
                        .write(2, &format!("Sedentary settings page unavailable: {error}"));
                }
            }
        }
        let tick_ctx = Arc::clone(&ctx);
        let timer = host.events()?.timer(
            TimerSpecV2 {
                delay_ms: TICK_MS,
                interval_ms: TICK_MS,
                ..Default::default()
            },
            move |_| tick_ctx.poll(),
        )?;
        let mut callbacks = vec![timer];
        if let Ok(assistant) = host.assistant() {
            let tool_ctx = Arc::clone(&ctx);
            match assistant.register(
                ASSISTANT_TOOL,
                ASSISTANT_DESCRIPTION,
                ASSISTANT_SCHEMA,
                move |arguments| handle_assistant_tool(&tool_ctx, arguments),
            ) {
                Ok(resource) => callbacks.push(resource),
                Err(error) => host
                    .log()
                    .write(2, &format!("Sedentary assistant tool unavailable: {error}")),
            }
        }
        Ok(Self {
            context: Some(ctx),
            callbacks,
        })
    }
}

unsafe extern "C" fn create(
    info: *const PluginCreateInfoV2,
    out: *mut PluginHandleV2,
) -> PluginStatus {
    if info.is_null() || out.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host supplies a live create descriptor and writable handle output.
    let info = unsafe { &*info };
    // SAFETY: The host keeps its instance table allocated through shutdown and destruction.
    let host = match unsafe { Host::from_raw(info.host_api, info.plugin_token) } {
        Ok(host) => host,
        Err(_) => return PluginStatus::Internal,
    };
    match Sedentary::new(host.clone()) {
        Ok(sedentary) => {
            // SAFETY: The checked output receives an owned instance until destroy is called.
            unsafe {
                *out = Box::into_raw(Box::new(sedentary)).cast();
            }
            PluginStatus::Ok
        }
        Err(error) => {
            host.log().write(
                3,
                &format!("Cannot create built-in sedentary reminder: {error}"),
            );
            PluginStatus::Internal
        }
    }
}

unsafe extern "C" fn shutdown(handle: *mut c_void) -> PluginStatus {
    if handle.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host passes the handle returned by `create` once per shutdown.
    let sedentary = unsafe { &mut *handle.cast::<Sedentary>() };
    sedentary.callbacks.clear();
    sedentary.context.take();
    PluginStatus::Ok
}

unsafe extern "C" fn destroy(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: `handle` came from `Box::into_raw` in `create` and is destroyed once.
    drop(unsafe { Box::from_raw(handle.cast::<Sedentary>()) });
}

impl Drop for Sedentary {
    fn drop(&mut self) {
        self.callbacks.clear();
        self.context.take();
    }
}
