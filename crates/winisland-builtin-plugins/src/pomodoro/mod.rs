// Modified by MOSS-dev-code, 2026-12;
mod locale;
mod view;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use winisland_plugin_api::sdk::{
    CallbackResource, Error, Event, Host, SettingsControl, SettingsResource, Surface,
};
use winisland_plugin_api::*;

use crate::json::{self, Json};

use self::locale::Text;

pub const ID: &str = "winisland-pomodoro";
pub const PAGE_KEY: &str = "pomodoro";

const STORE_KEY: &str = "pomodoro-state-v1";
const PAGE_WIDTH: f32 = 360.0;
const PAGE_HEIGHT: f32 = 200.0;
const TICK_MS: u64 = 250;

const DEFAULT_FOCUS_MINUTES: u32 = 25;
const DEFAULT_SHORT_MINUTES: u32 = 5;
const DEFAULT_LONG_MINUTES: u32 = 15;
const DEFAULT_LONG_EVERY: u32 = 4;
const FOCUS_RANGE: (u32, u32) = (1, 90);
const SHORT_RANGE: (u32, u32) = (1, 30);
const LONG_RANGE: (u32, u32) = (1, 60);
const LONG_EVERY_RANGE: (u32, u32) = (2, 8);
const ASSISTANT_TOOL: &str = "pomodoro";
const ASSISTANT_DESCRIPTION: &str = "Control WinIsland's Pomodoro timer. Use status to read the phase, running state, remaining time and settings. Use configure to change focus_minutes, short_minutes, long_minutes, long_every or auto_start. start begins or resumes the current phase, pause pauses it, reset restarts the current phase, skip moves to the next phase, and open_page shows the Pomodoro page on the island. Configure before start when the user asks for particular durations.";
const ASSISTANT_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "action": {
      "type": "string",
      "enum": ["status", "start", "pause", "resume", "reset", "skip", "configure", "open_page"],
      "description": "The Pomodoro operation to perform."
    },
    "focus_minutes": {"type": "integer", "minimum": 1, "maximum": 90},
    "short_minutes": {"type": "integer", "minimum": 1, "maximum": 30},
    "long_minutes": {"type": "integer", "minimum": 1, "maximum": 60},
    "long_every": {"type": "integer", "minimum": 2, "maximum": 8},
    "auto_start": {"type": "boolean"}
  },
  "required": ["action"],
  "additionalProperties": false
}"#;

pub fn descriptor() -> PluginDescriptorV2 {
    PluginDescriptorV2 {
        struct_size: std::mem::size_of::<PluginDescriptorV2>() as u32,
        abi_version: ABI_VERSION_2,
        capabilities: CAP_SURFACE
            | CAP_INPUT
            | CAP_EVENTS
            | CAP_TEXT
            | CAP_SYSTEM
            | CAP_STORE
            | CAP_NOTIFY
            | CAP_SETTINGS
            | CAP_ASSISTANT,
        metadata: PluginMetadataC::new(
            ID,
            "Pomodoro",
            env!("CARGO_PKG_VERSION"),
            "WinIsland",
            "Focus and break timer with completed-session alerts.",
        ),
        create: Some(create),
        shutdown: Some(shutdown),
        destroy: Some(destroy),
        on_tick: Some(tick),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Primary,
    Reset,
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Focus,
    ShortBreak,
    LongBreak,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    focus_minutes: u32,
    short_minutes: u32,
    long_minutes: u32,
    long_every: u32,
    auto_start: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            focus_minutes: DEFAULT_FOCUS_MINUTES,
            short_minutes: DEFAULT_SHORT_MINUTES,
            long_minutes: DEFAULT_LONG_MINUTES,
            long_every: DEFAULT_LONG_EVERY,
            auto_start: false,
        }
    }
}

impl Settings {
    fn valid(&self) -> bool {
        in_range(self.focus_minutes, FOCUS_RANGE)
            && in_range(self.short_minutes, SHORT_RANGE)
            && in_range(self.long_minutes, LONG_RANGE)
            && in_range(self.long_every, LONG_EVERY_RANGE)
    }
}

fn in_range(value: u32, (minimum, maximum): (u32, u32)) -> bool {
    (minimum..=maximum).contains(&value)
}

pub(crate) fn total_ms(phase: Phase, settings: &Settings) -> u64 {
    let minutes = match phase {
        Phase::Focus => settings.focus_minutes,
        Phase::ShortBreak => settings.short_minutes,
        Phase::LongBreak => settings.long_minutes,
    };
    u64::from(minutes) * 60_000
}

#[derive(Clone, Debug)]
pub(crate) struct Saved {
    pub(crate) settings: Settings,
    pub(crate) phase: Phase,
    pub(crate) cycle_focus: u32,
    pub(crate) total_focus: u32,
    pub(crate) remaining_ms: u64,
}

impl Default for Saved {
    fn default() -> Self {
        let settings = Settings::default();
        let phase = Phase::Focus;
        let remaining_ms = total_ms(phase, &settings);
        Self {
            settings,
            phase,
            cycle_focus: 0,
            total_focus: 0,
            remaining_ms,
        }
    }
}

impl Saved {
    fn encode(&self) -> String {
        format!(
            "focus_minutes={}\nshort_minutes={}\nlong_minutes={}\nlong_every={}\nauto_start={}\nphase={}\ncycle_focus={}\ntotal_focus={}\nremaining_ms={}\n",
            self.settings.focus_minutes,
            self.settings.short_minutes,
            self.settings.long_minutes,
            self.settings.long_every,
            u8::from(self.settings.auto_start),
            match self.phase {
                Phase::Focus => "focus",
                Phase::ShortBreak => "short",
                Phase::LongBreak => "long",
            },
            self.cycle_focus,
            self.total_focus,
            self.remaining_ms,
        )
    }

    fn decode(text: &str) -> Option<Self> {
        let mut saved = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "focus_minutes" => saved.settings.focus_minutes = value.parse().ok()?,
                "short_minutes" => saved.settings.short_minutes = value.parse().ok()?,
                "long_minutes" => saved.settings.long_minutes = value.parse().ok()?,
                "long_every" => saved.settings.long_every = value.parse().ok()?,
                "auto_start" => saved.settings.auto_start = matches!(value, "1" | "true"),
                "phase" => {
                    saved.phase = match value {
                        "focus" => Phase::Focus,
                        "short" => Phase::ShortBreak,
                        "long" => Phase::LongBreak,
                        _ => return None,
                    }
                }
                "cycle_focus" => saved.cycle_focus = value.parse().ok()?,
                "total_focus" => saved.total_focus = value.parse().ok()?,
                "remaining_ms" => saved.remaining_ms = value.parse().ok()?,
                _ => {}
            }
        }
        if !saved.settings.valid() {
            return None;
        }
        saved.cycle_focus = saved.cycle_focus.min(saved.settings.long_every);
        let total = total_ms(saved.phase, &saved.settings);
        saved.remaining_ms = saved.remaining_ms.clamp(1, total);
        Some(saved)
    }
}

pub(crate) struct State {
    pub(crate) saved: Saved,
    pub(crate) language: String,
    deadline: Option<Instant>,
    pub(crate) hover: Option<Action>,
    pub(crate) regions: Vec<Action>,
}

impl State {
    fn new(language: String, saved: Saved) -> Self {
        Self {
            saved,
            language,
            deadline: None,
            hover: None,
            regions: Vec::new(),
        }
    }

    pub(crate) fn running(&self) -> bool {
        self.deadline.is_some()
    }

    pub(crate) fn remaining(&self, now: Instant) -> u64 {
        self.deadline.map_or(self.saved.remaining_ms, |deadline| {
            u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX)
        })
    }

    fn primary(&mut self, now: Instant) {
        if let Some(deadline) = self.deadline {
            let remaining = u64::try_from(deadline.saturating_duration_since(now).as_millis())
                .unwrap_or(u64::MAX);
            if remaining == 0 {
                return;
            }
            self.saved.remaining_ms = remaining.max(1);
            self.deadline = None;
        } else {
            if self.saved.remaining_ms == 0 {
                self.saved.remaining_ms = total_ms(self.saved.phase, &self.saved.settings);
            }
            self.deadline = Some(now + Duration::from_millis(self.saved.remaining_ms));
        }
    }

    fn reset(&mut self) {
        self.deadline = None;
        self.saved.remaining_ms = total_ms(self.saved.phase, &self.saved.settings);
    }

    fn skip(&mut self) {
        self.deadline = None;
        self.advance(false);
    }

    fn advance(&mut self, completed: bool) {
        let previous = self.saved.phase;
        if completed && previous == Phase::Focus {
            self.saved.total_focus = self.saved.total_focus.saturating_add(1);
            self.saved.cycle_focus = self.saved.cycle_focus.saturating_add(1);
        }
        if previous == Phase::LongBreak {
            self.saved.cycle_focus = 0;
        }
        self.saved.phase = match previous {
            Phase::Focus
                if completed && self.saved.cycle_focus >= self.saved.settings.long_every =>
            {
                Phase::LongBreak
            }
            Phase::Focus => Phase::ShortBreak,
            Phase::ShortBreak | Phase::LongBreak => Phase::Focus,
        };
        self.saved.remaining_ms = total_ms(self.saved.phase, &self.saved.settings);
    }
}

struct Context {
    host: Host,
    page: Surface,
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
                settings_controls(&state.saved, locale::text(&state.language)),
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
                .write(2, &format!("Pomodoro settings update failed: {error}"));
            self.settings_dirty.store(true, Ordering::Release);
        }
    }

    fn refresh_language(&self) -> bool {
        let Ok(language) = self
            .host
            .system()
            .and_then(|system| system.current_language())
        else {
            return false;
        };
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.language == language {
            return false;
        }
        state.language = language;
        let title = locale::text(&state.language).title;
        drop(state);
        if let Err(error) = self.page.update(page_spec(title)) {
            self.host
                .log()
                .write(2, &format!("Pomodoro page title update failed: {error}"));
        }
        self.mark_settings_dirty();
        true
    }

    fn dismiss_alert(&self) {
        if let Ok(notification) = self.host.notification() {
            let _ = notification.dismiss_alert();
        }
    }

    fn poll(&self) {
        self.refresh_language();
        let now = Instant::now();
        let finished = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            let Some(deadline) = state.deadline else {
                drop(state);
                self.refresh_settings_page_if_dirty();
                return;
            };
            if now < deadline {
                drop(state);
                self.refresh_settings_page_if_dirty();
                return;
            }
            let previous = state.saved.phase;
            state.deadline = None;
            state.advance(true);
            let next = state.saved.remaining_ms;
            if state.saved.settings.auto_start {
                state.deadline = Some(now + Duration::from_millis(next));
            }
            let text = locale::text(&state.language);
            let (title, body) = if previous == Phase::Focus {
                (
                    text.focus_done_title.to_owned(),
                    locale::fill(text.focus_done_body, &state.saved.total_focus.to_string()),
                )
            } else {
                (
                    text.break_done_title.to_owned(),
                    text.break_done_body.to_owned(),
                )
            };
            Some((title, body, state.saved.clone()))
        };
        if let Some((title, body, saved)) = finished {
            if let Err(error) = persist(&self.host, &saved) {
                self.host
                    .log()
                    .write(2, &format!("Cannot save Pomodoro state: {error}"));
            }
            match self.host.notification() {
                Ok(notification) => {
                    if let Err(error) = notification.alert(&title, &body, "") {
                        self.host
                            .log()
                            .write(2, &format!("Pomodoro reminder alert failed: {error}"));
                    }
                }
                Err(error) => self
                    .host
                    .log()
                    .write(2, &format!("Pomodoro notification unavailable: {error}")),
            }
            self.mark_settings_dirty();
            self.page.request_redraw();
        }
        self.refresh_settings_page_if_dirty();
    }

    fn handle_input(&self, event: &Event) {
        let mut changed = false;
        let mut clicked = false;
        match event.detail {
            INPUT_ENTER | INPUT_MOVE | INPUT_LEAVE | INPUT_CANCEL | INPUT_BLUR => {
                let Ok(mut state) = self.state.lock() else {
                    return;
                };
                let hover = if matches!(event.detail, INPUT_ENTER | INPUT_MOVE) {
                    usize::try_from(event.sequence.saturating_sub(1))
                        .ok()
                        .and_then(|index| state.regions.get(index).copied())
                } else {
                    None
                };
                if state.hover != hover {
                    state.hover = hover;
                    changed = true;
                }
            }
            INPUT_DOWN if event.code == 1 => {
                let Ok(mut state) = self.state.lock() else {
                    return;
                };
                let action = usize::try_from(event.sequence.saturating_sub(1))
                    .ok()
                    .and_then(|index| state.regions.get(index).copied());
                let Some(action) = action else {
                    return;
                };
                let now = Instant::now();
                match action {
                    Action::Primary => state.primary(now),
                    Action::Reset => state.reset(),
                    Action::Skip => state.skip(),
                }
                let saved = state.saved.clone();
                drop(state);
                if let Err(error) = persist(&self.host, &saved) {
                    self.host
                        .log()
                        .write(2, &format!("Cannot save Pomodoro state: {error}"));
                }
                clicked = true;
                changed = true;
            }
            _ => {}
        }
        if clicked {
            self.dismiss_alert();
        }
        if changed {
            self.page.request_redraw();
        }
    }

    fn draw(&self, widget: WidgetId) -> Result<(), Error> {
        if widget != self.page.id() {
            return Err(Error::StaleHandle);
        }
        let (width, height) = self.page.logical_size();
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        self.refresh_settings_page_if_dirty();
        let (regions, list) = {
            let mut state = self.state.lock().map_err(|_| Error::Internal)?;
            let (regions, actions) = view::regions(width, height);
            state.regions = actions;
            let list = view::draw(&self.host, &state, width, height, Instant::now())?;
            (regions, list)
        };
        self.host.input()?.set_regions(self.page.id(), &regions)?;
        self.page.submit(list.finish())
    }
}

fn page_spec(title: &str) -> SurfaceSpecV2 {
    SurfaceSpecV2 {
        kind: SURFACE_PAGE,
        flags: SURFACE_ENABLED,
        order: i32::MIN,
        width: PAGE_WIDTH,
        height: PAGE_HEIGHT,
        key: str_to_fixed(PAGE_KEY),
        title: str_to_fixed(title),
        ..Default::default()
    }
}

fn persist(host: &Host, saved: &Saved) -> Result<(), String> {
    host.store()
        .map_err(|error| error.to_string())?
        .set(STORE_KEY, saved.encode().as_bytes())
        .map_err(|error| error.to_string())
}

fn settings_controls(saved: &Saved, text: &Text) -> Vec<SettingsControl> {
    vec![
        SettingsControl::Section(text.title.to_owned()),
        SettingsControl::GroupStart,
        SettingsControl::Label(locale::fill(
            text.settings_summary,
            &saved.total_focus.to_string(),
        )),
        SettingsControl::Switch {
            key: "auto_start".into(),
            label: text.settings_auto.into(),
            value: saved.settings.auto_start,
            enabled: true,
        },
        SettingsControl::Label(text.settings_auto_note.into()),
        SettingsControl::Stepper {
            key: "focus_minutes".into(),
            label: text.settings_focus.into(),
            value: f64::from(saved.settings.focus_minutes),
            minimum: f64::from(FOCUS_RANGE.0),
            maximum: f64::from(FOCUS_RANGE.1),
            step: 1.0,
            enabled: true,
        },
        SettingsControl::Stepper {
            key: "short_minutes".into(),
            label: text.settings_short.into(),
            value: f64::from(saved.settings.short_minutes),
            minimum: f64::from(SHORT_RANGE.0),
            maximum: f64::from(SHORT_RANGE.1),
            step: 1.0,
            enabled: true,
        },
        SettingsControl::Stepper {
            key: "long_minutes".into(),
            label: text.settings_long.into(),
            value: f64::from(saved.settings.long_minutes),
            minimum: f64::from(LONG_RANGE.0),
            maximum: f64::from(LONG_RANGE.1),
            step: 1.0,
            enabled: true,
        },
        SettingsControl::Stepper {
            key: "long_every".into(),
            label: text.settings_every.into(),
            value: f64::from(saved.settings.long_every),
            minimum: f64::from(LONG_EVERY_RANGE.0),
            maximum: f64::from(LONG_EVERY_RANGE.1),
            step: 1.0,
            enabled: true,
        },
        SettingsControl::Label(text.settings_hint.into()),
        SettingsControl::GroupEnd,
        SettingsControl::GroupStart,
        SettingsControl::Button {
            key: "open_page".into(),
            label: text.settings_open.into(),
            button: text.settings_open_button.into(),
            enabled: true,
        },
        SettingsControl::GroupEnd,
    ]
}

fn parse_minutes(value: &str, (minimum, maximum): (u32, u32)) -> Result<u32, String> {
    let number = value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or("Invalid Pomodoro setting value")?
        .round();
    if number < f64::from(minimum) || number > f64::from(maximum) {
        return Err("Pomodoro setting is out of range".into());
    }
    Ok(number as u32)
}

fn handle_settings_change(ctx: &Context, key: &str, value: &str) -> Result<(), String> {
    if key == "open_page" {
        return ctx.page.show().map_err(|error| error.to_string());
    }
    let mut state = ctx
        .state
        .lock()
        .map_err(|_| "Pomodoro state is unavailable".to_owned())?;
    let mut next = state.saved.clone();
    match key {
        "auto_start" => {
            next.settings.auto_start = match value {
                "true" => true,
                "false" => false,
                _ => return Err("Invalid automatic start value".into()),
            };
        }
        "focus_minutes" => next.settings.focus_minutes = parse_minutes(value, FOCUS_RANGE)?,
        "short_minutes" => next.settings.short_minutes = parse_minutes(value, SHORT_RANGE)?,
        "long_minutes" => next.settings.long_minutes = parse_minutes(value, LONG_RANGE)?,
        "long_every" => next.settings.long_every = parse_minutes(value, LONG_EVERY_RANGE)?,
        _ => return Err("Unknown Pomodoro setting".into()),
    }
    next.phase = Phase::Focus;
    next.cycle_focus = 0;
    next.remaining_ms = total_ms(next.phase, &next.settings);
    persist(&ctx.host, &next)?;
    state.saved = next;
    state.deadline = None;
    drop(state);
    ctx.dismiss_alert();
    ctx.mark_settings_dirty();
    ctx.page.request_redraw();
    Ok(())
}

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Focus => "focus",
        Phase::ShortBreak => "short_break",
        Phase::LongBreak => "long_break",
    }
}

fn assistant_status(state: &State, now: Instant) -> String {
    format!(
        "\"phase\":{},\"running\":{},\"remaining_seconds\":{},\"cycle_focus\":{},\"total_focus\":{},\"focus_minutes\":{},\"short_minutes\":{},\"long_minutes\":{},\"long_every\":{},\"auto_start\":{}",
        json::string(phase_name(state.saved.phase)),
        state.running(),
        state.remaining(now).div_ceil(1000),
        state.saved.cycle_focus,
        state.saved.total_focus,
        state.saved.settings.focus_minutes,
        state.saved.settings.short_minutes,
        state.saved.settings.long_minutes,
        state.saved.settings.long_every,
        state.saved.settings.auto_start,
    )
}

fn assistant_minutes(value: &Json, range: (u32, u32)) -> Result<u32, String> {
    let number = match value {
        Json::Number(number) => Some(*number),
        Json::String(text) => text.parse::<f64>().ok(),
        _ => None,
    }
    .filter(|value| value.is_finite())
    .ok_or("Pomodoro minutes must be a number")?
    .round();
    if number < f64::from(range.0) || number > f64::from(range.1) {
        return Err(format!(
            "Pomodoro minutes must be between {} and {}",
            range.0, range.1
        ));
    }
    Ok(number as u32)
}

fn configure_pomodoro(settings: &mut Settings, args: &Json) -> Result<bool, String> {
    let mut changed = false;
    if let Some(value) = args.get("focus_minutes") {
        settings.focus_minutes = assistant_minutes(value, FOCUS_RANGE)?;
        changed = true;
    }
    if let Some(value) = args.get("short_minutes") {
        settings.short_minutes = assistant_minutes(value, SHORT_RANGE)?;
        changed = true;
    }
    if let Some(value) = args.get("long_minutes") {
        settings.long_minutes = assistant_minutes(value, LONG_RANGE)?;
        changed = true;
    }
    if let Some(value) = args.get("long_every") {
        settings.long_every = assistant_minutes(value, LONG_EVERY_RANGE)?;
        changed = true;
    }
    if let Some(value) = args.get("auto_start") {
        settings.auto_start = value
            .as_bool()
            .or_else(|| {
                value.as_str().and_then(|text| match text {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                })
            })
            .ok_or("auto_start must be true or false")?;
        changed = true;
    }
    Ok(changed)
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
    let now = Instant::now();
    let mut state = ctx
        .state
        .lock()
        .map_err(|_| "Pomodoro state is unavailable".to_owned())?;
    let mut changed = false;
    let mut open_page = false;
    match action {
        "status" => {}
        "open_page" => open_page = true,
        "start" | "resume" => {
            if !state.running() {
                state.primary(now);
                changed = true;
            }
        }
        "pause" => {
            if state.running() {
                state.primary(now);
                changed = true;
            }
        }
        "reset" => {
            state.reset();
            changed = true;
        }
        "skip" => {
            state.skip();
            changed = true;
        }
        "configure" => {
            let mut next = state.saved.clone();
            if !configure_pomodoro(&mut next.settings, &args)? {
                return Err("configure requires at least one Pomodoro setting".into());
            }
            if !next.settings.valid() {
                return Err("Pomodoro settings are out of range".into());
            }
            next.phase = Phase::Focus;
            next.cycle_focus = 0;
            next.remaining_ms = total_ms(next.phase, &next.settings);
            persist(&ctx.host, &next)?;
            state.saved = next;
            state.deadline = None;
            changed = true;
        }
        _ => return Err("Unknown Pomodoro action".into()),
    }
    if changed && action != "configure" {
        persist(&ctx.host, &state.saved)?;
    }
    let result = format!(
        "{{\"action\":{},\"{}}}",
        json::string(action),
        assistant_status(&state, now)
    );
    drop(state);
    if open_page {
        ctx.page.show().map_err(|error| error.to_string())?;
        ctx.dismiss_alert();
        ctx.page.request_redraw();
    }
    if changed {
        ctx.dismiss_alert();
        ctx.mark_settings_dirty();
        ctx.page.request_redraw();
    }
    Ok(result)
}

struct Pomodoro {
    context: Option<Arc<Context>>,
    callbacks: Vec<CallbackResource>,
}

impl Pomodoro {
    fn new(host: Host) -> Result<Self, Error> {
        let language = host
            .system()
            .and_then(|system| system.current_language())
            .unwrap_or_else(|_| String::from("en_us"));
        let text = locale::text(&language);
        let page = host.surfaces()?.create(page_spec(text.title))?;
        let mut saved = Saved::default();
        if let Ok(store) = host.store()
            && let Ok(Some(bytes)) = store.get(STORE_KEY)
        {
            match std::str::from_utf8(&bytes) {
                Ok(text) => match Saved::decode(text) {
                    Some(value) => saved = value,
                    None => host
                        .log()
                        .write(2, "Cannot load saved Pomodoro state: invalid data"),
                },
                Err(_) => host
                    .log()
                    .write(2, "Cannot load saved Pomodoro state: not UTF-8"),
            }
        }
        let state = Mutex::new(State::new(language, saved));
        let ctx = Arc::new(Context {
            host: host.clone(),
            page,
            state,
            settings_dirty: AtomicBool::new(false),
            settings_page: Mutex::new(None),
        });
        if let Ok(settings) = host.settings() {
            let controls = match ctx.state.lock() {
                Ok(state) => settings_controls(&state.saved, locale::text(&state.language)),
                Err(_) => Vec::new(),
            };
            let weak: Weak<Context> = Arc::downgrade(&ctx);
            match settings.create_controls("pomodoro", text.title, &controls, move |key, value| {
                match weak.upgrade() {
                    Some(ctx) => handle_settings_change(&ctx, key, value),
                    None => Err("Pomodoro is shutting down".into()),
                }
            }) {
                Ok(resource) => {
                    if let Ok(mut slot) = ctx.settings_page.lock() {
                        *slot = Some(resource);
                    }
                }
                Err(error) => {
                    host.log()
                        .write(2, &format!("Pomodoro settings page unavailable: {error}"));
                }
            }
        }
        let events = host.events()?;
        let input_ctx = Arc::clone(&ctx);
        let input = events.subscribe(EVENT_INPUT, ctx.page.id(), move |event| {
            input_ctx.handle_input(&event);
        })?;
        let tick_ctx = Arc::clone(&ctx);
        let timer = events.timer(
            TimerSpecV2 {
                target: ctx.page.id(),
                delay_ms: TICK_MS,
                interval_ms: TICK_MS,
                ..Default::default()
            },
            move |_| tick_ctx.poll(),
        )?;
        let mut callbacks = vec![input, timer];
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
                    .write(2, &format!("Pomodoro assistant tool unavailable: {error}")),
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
    match Pomodoro::new(host.clone()) {
        Ok(pomodoro) => {
            // SAFETY: The checked output receives an owned instance until destroy is called.
            unsafe {
                *out = Box::into_raw(Box::new(pomodoro)).cast();
            }
            PluginStatus::Ok
        }
        Err(error) => {
            host.log()
                .write(3, &format!("Cannot create built-in Pomodoro: {error}"));
            PluginStatus::Internal
        }
    }
}

unsafe extern "C" fn shutdown(handle: *mut c_void) -> PluginStatus {
    if handle.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host passes the handle returned by `create` once per shutdown.
    let pomodoro = unsafe { &mut *handle.cast::<Pomodoro>() };
    pomodoro.callbacks.clear();
    pomodoro.context.take();
    PluginStatus::Ok
}

unsafe extern "C" fn destroy(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: `handle` came from `Box::into_raw` in `create` and is destroyed once.
    drop(unsafe { Box::from_raw(handle.cast::<Pomodoro>()) });
}

unsafe extern "C" fn tick(handle: *mut c_void, widget: WidgetId, _: f64) -> PluginStatus {
    if handle.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host worker holds the live instance until it is joined before shutdown.
    let pomodoro = unsafe { &*handle.cast::<Pomodoro>() };
    let Some(ctx) = &pomodoro.context else {
        return PluginStatus::StaleHandle;
    };
    if let Err(error) = ctx.draw(widget) {
        ctx.host
            .log()
            .write(3, &format!("Built-in Pomodoro tick failed: {error}"));
    }
    PluginStatus::Ok
}

impl Drop for Pomodoro {
    fn drop(&mut self) {
        self.callbacks.clear();
        self.context.take();
    }
}
