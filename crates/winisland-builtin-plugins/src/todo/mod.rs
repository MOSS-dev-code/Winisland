// Modified by MOSS-dev-code, 2026-12;
mod locale;
mod state;
mod view;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use winisland_plugin_api::sdk::{
    CallbackResource, Error, Event, Host, SettingsControl, SettingsResource, Surface,
};
use winisland_plugin_api::*;

use self::locale::Text;
use self::state::{Action, Field, LocalTime, Quick as TodoQuick, Saved, State};
use crate::json::{self, Json};

pub const ID: &str = "winisland-todo";
pub const PAGE_KEY: &str = "todo";

const STORE_KEY: &str = "todo-state-v1";
const PAGE_WIDTH: f32 = 360.0;
const PAGE_HEIGHT: f32 = 200.0;
const TICK_MS: u64 = 1000;
const MAX_REMINDER_MINUTES: u64 = 10 * 366 * 1440;

const LIST_TOOL: &str = "todo_list";
const LIST_DESCRIPTION: &str = "List WinIsland to-do tasks. filter defaults to all. Returns task ids, titles, completion, reminder time and overdue state. Use this before updating or deleting a task when its id is unknown.";
const LIST_SCHEMA: &str = r#"{"type":"object","properties":{"filter":{"type":"string","enum":["all","open","done"]},"query":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}}}"#;

const ADD_TOOL: &str = "todo_add";
const ADD_DESCRIPTION: &str = "Add a task to WinIsland's built-in to-do list. Set remind_at using local time in the format shown in the system prompt (YYYY-MM-DD HH:MM, tomorrow 09:00, 15m), or remind_in_minutes. Omit both to use the plugin default reminder setting. Use this when the user asks to remember a task or set a to-do reminder.";
const ADD_SCHEMA: &str = r#"{"type":"object","properties":{"title":{"type":"string"},"remind_at":{"type":"string","description":"Local reminder time: YYYY-MM-DD HH:MM, tomorrow 09:00 or 30m."},"remind_in_minutes":{"type":"integer","minimum":1,"maximum":525600}},"required":["title"]}"#;

const UPDATE_TOOL: &str = "todo_update";
const UPDATE_DESCRIPTION: &str = "Change a WinIsland to-do task. id is required. Provide new title, completed, remind_at (an empty string clears it), or remind_in_minutes. Use todo_list first if the id is unknown.";
const UPDATE_SCHEMA: &str = r#"{"type":"object","properties":{"id":{"type":"integer","minimum":1},"title":{"type":"string"},"remind_at":{"type":"string"},"remind_in_minutes":{"type":"integer","minimum":1,"maximum":525600},"completed":{"type":"boolean"}},"required":["id"]}"#;

const COMPLETE_TOOL: &str = "todo_complete";
const COMPLETE_DESCRIPTION: &str = "Mark a WinIsland to-do task as completed or reopen it. completed defaults to true. Returns the updated task.";
const COMPLETE_SCHEMA: &str = r#"{"type":"object","properties":{"id":{"type":"integer","minimum":1},"completed":{"type":"boolean"}},"required":["id"]}"#;

const DELETE_TOOL: &str = "todo_delete";
const DELETE_DESCRIPTION: &str = "Permanently delete a WinIsland to-do task by id. Use only when the user asks to delete or remove it.";
const DELETE_SCHEMA: &str =
    r#"{"type":"object","properties":{"id":{"type":"integer","minimum":1}},"required":["id"]}"#;

const TOOLS: [(&str, &str, &str); 5] = [
    (LIST_TOOL, LIST_DESCRIPTION, LIST_SCHEMA),
    (ADD_TOOL, ADD_DESCRIPTION, ADD_SCHEMA),
    (UPDATE_TOOL, UPDATE_DESCRIPTION, UPDATE_SCHEMA),
    (COMPLETE_TOOL, COMPLETE_DESCRIPTION, COMPLETE_SCHEMA),
    (DELETE_TOOL, DELETE_DESCRIPTION, DELETE_SCHEMA),
];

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
            | CAP_ASSISTANT
            | CAP_SETTINGS,
        metadata: PluginMetadataC::new(
            ID,
            "To-do",
            env!("CARGO_PKG_VERSION"),
            "WinIsland",
            "To-do list with timed reminders, assistant tools and reminder preferences.",
        ),
        create: Some(create),
        shutdown: Some(shutdown),
        destroy: Some(destroy),
        on_tick: Some(tick),
    }
}

struct Context {
    host: Host,
    page: Surface,
    state: Mutex<State>,
    settings_dirty: AtomicBool,
    settings_page: Mutex<Option<SettingsResource>>,
}

struct Todo {
    context: Option<Arc<Context>>,
    callbacks: Vec<CallbackResource>,
}

impl Context {
    fn now(&self) -> LocalTime {
        self.host
            .system()
            .and_then(|system| system.local_datetime())
            .map_or(LocalTime::default(), |time| LocalTime {
                year: time.year,
                month: time.month,
                day: time.day,
                hour: time.hour,
                minute: time.minute,
            })
    }

    fn mark_settings_dirty(&self) {
        self.settings_dirty.store(true, Ordering::Release);
    }

    fn refresh_settings_page_if_dirty(&self) {
        if !self.settings_dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let (title, controls) = match self.state.lock() {
            Ok(state) => (
                state.text().title.to_owned(),
                settings_controls(&state.saved, state.text()),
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
                .write(2, &format!("To-do settings update failed: {error}"));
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
        let title = state.text().title;
        let page = page_spec(title);
        drop(state);
        if let Err(error) = self.page.update(page) {
            self.host
                .log()
                .write(2, &format!("To-do page title update failed: {error}"));
        }
        self.mark_settings_dirty();
        true
    }

    fn poll(&self) {
        self.refresh_language();
        let now = self.now();
        let due = {
            let Ok(state) = self.state.lock() else {
                return;
            };
            let due = state.saved.due(now);
            if due.is_empty() {
                None
            } else {
                let text = state.text();
                let ids: Vec<u64> = due.iter().map(|todo| todo.id).collect();
                let body = if due.len() == 1 {
                    locale::fill(text.reminder_body, &due[0].title)
                } else {
                    locale::fill2(
                        text.reminder_more,
                        &due[0].title,
                        &(due.len() - 1).to_string(),
                    )
                };
                let title = text.reminder_title.to_owned();
                Some((ids, title, body))
            }
        };
        let Some((ids, title, body)) = due else {
            self.refresh_settings_page_if_dirty();
            return;
        };
        let notified = self
            .host
            .notification()
            .and_then(|notification| notification.alert(&title, &body, locale::icon_path()));
        if let Err(error) = notified {
            self.host
                .log()
                .write(2, &format!("To-do reminder alert failed: {error}"));
            return;
        }
        let saved = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            state.saved.mark_notified(&ids);
            state.saved.encode()
        };
        if let Err(error) = persist_text(&self.host, &saved) {
            self.host
                .log()
                .write(2, &format!("Cannot save reminder state: {error}"));
        }
        self.mark_settings_dirty();
        self.refresh_settings_page_if_dirty();
    }

    fn handle_input(&self, event: &Event) {
        let action = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(_) => return,
            };
            self.handle_key_or_text(&mut state, event);
            let index = usize::try_from(event.sequence.saturating_sub(1)).ok();
            index.and_then(|index| state.regions.get(index).copied())
        };
        let Some(action) = action else {
            return;
        };
        match event.detail {
            INPUT_FOCUS => {
                if let Ok(mut state) = self.state.lock()
                    && let Action::Field(field) = action
                {
                    state.active_field = Some(field);
                }
            }
            INPUT_BLUR => {
                if let Ok(mut state) = self.state.lock() {
                    state.active_field = None;
                }
            }
            INPUT_WHEEL => {
                if matches!(action, Action::List)
                    && let Ok(mut state) = self.state.lock()
                {
                    let total = state.saved.ordered().len();
                    let max = total.saturating_sub(view::VISIBLE_COUNT);
                    if event.delta.1 < 0.0 {
                        state.scroll = (state.scroll + 1).min(max);
                    } else if event.delta.1 > 0.0 {
                        state.scroll = state.scroll.saturating_sub(1);
                    }
                }
            }
            INPUT_DOWN if event.code == 1 => self.activate(action),
            _ => {}
        }
    }

    fn handle_key_or_text(&self, state: &mut State, event: &Event) {
        match event.detail {
            INPUT_TEXT => {
                let Some(field) = state.active_field else {
                    return;
                };
                let Ok(text) = std::str::from_utf8(&event.data) else {
                    return;
                };
                let clean: String = text
                    .chars()
                    .filter(|character| !character.is_control())
                    .collect();
                let Some(editor) = state.editing.as_mut() else {
                    return;
                };
                let target = match field {
                    Field::Title => &mut editor.title,
                    Field::Reminder => &mut editor.reminder,
                };
                let limit = if field == Field::Title { 180 } else { 64 };
                for character in clean.chars() {
                    if target.chars().count() >= limit {
                        break;
                    }
                    target.push(character);
                }
                editor.error = None;
            }
            INPUT_KEY_DOWN => match event.code {
                KEY_BACKSPACE => {
                    if let Some(field) = state.active_field
                        && let Some(editor) = state.editing.as_mut()
                    {
                        let target = match field {
                            Field::Title => &mut editor.title,
                            Field::Reminder => &mut editor.reminder,
                        };
                        target.pop();
                        editor.error = None;
                    }
                }
                KEY_TAB => {
                    state.active_field = match state.active_field {
                        Some(Field::Title) => Some(Field::Reminder),
                        _ => Some(Field::Title),
                    };
                    if let Some(editor) = state.editing.as_mut() {
                        editor.error = None;
                    }
                }
                KEY_ESCAPE => {
                    state.close_editor();
                }
                KEY_ENTER => {
                    if let Err(error) = self.save_editor(state)
                        && let Some(editor) = state.editing.as_mut()
                    {
                        editor.error = Some(error);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn activate(&self, action: Action) {
        match action {
            Action::New => {
                if let Ok(mut state) = self.state.lock() {
                    state.open_new();
                }
            }
            Action::Row(id) => {
                if let Ok(mut state) = self.state.lock() {
                    state.open_edit(id);
                }
            }
            Action::Toggle(id) => {
                let Ok(state) = self.state.lock() else {
                    return;
                };
                let Some(todo) = state.saved.find(id) else {
                    return;
                };
                let completed = !todo.completed;
                drop(state);
                if let Err(error) = commit_saved(self, |saved| saved.set_completed(id, completed)) {
                    self.host
                        .log()
                        .write(2, &format!("Cannot update to-do: {error}"));
                }
            }
            Action::List => {}
            Action::Field(field) => {
                if let Ok(mut state) = self.state.lock() {
                    state.active_field = Some(field);
                }
            }
            Action::Quick(quick) => {
                let now = self.now();
                let value = match quick {
                    TodoQuick::Plus10 => now.add_minutes(10).map(LocalTime::full),
                    TodoQuick::Plus60 => now.add_minutes(60).map(LocalTime::full),
                    TodoQuick::Tomorrow => now.add_minutes(1440).map(|date| {
                        LocalTime {
                            hour: 9,
                            minute: 0,
                            ..date
                        }
                        .full()
                    }),
                    TodoQuick::Clear => Some(String::new()),
                };
                let Some(value) = value else {
                    return;
                };
                if let Ok(mut state) = self.state.lock()
                    && let Some(editor) = state.editing.as_mut()
                {
                    editor.reminder = value;
                    editor.error = None;
                }
            }
            Action::Save => {
                let mut state = match self.state.lock() {
                    Ok(state) => state,
                    Err(_) => return,
                };
                if let Err(error) = self.save_editor(&mut state)
                    && let Some(editor) = state.editing.as_mut()
                {
                    editor.error = Some(error);
                }
            }
            Action::Cancel => {
                if let Ok(mut state) = self.state.lock() {
                    state.close_editor();
                }
            }
            Action::Delete => {
                let id = self
                    .state
                    .lock()
                    .ok()
                    .and_then(|state| state.editing.as_ref().and_then(|editor| editor.id));
                let Some(id) = id else {
                    return;
                };
                if let Err(error) = commit_saved(self, |saved| saved.remove(id)) {
                    self.host
                        .log()
                        .write(2, &format!("Cannot delete to-do: {error}"));
                    return;
                }
                if let Ok(mut state) = self.state.lock() {
                    state.close_editor();
                }
            }
        }
    }

    fn save_editor(&self, state: &mut State) -> Result<(), String> {
        let Some(editor) = state.editing.clone() else {
            return Ok(());
        };
        let text = state.text();
        if editor.title.trim().is_empty() {
            return Err(text.empty_title.to_owned());
        }
        let now = self.now();
        let reminder =
            state::parse_reminder(&editor.reminder, now).map_err(|()| text.bad_time.to_owned())?;
        let reminder = match (editor.id, reminder) {
            (None, None) if state.saved.default_reminder_minutes > 0 => {
                now.add_minutes(i64::from(state.saved.default_reminder_minutes))
            }
            (_, reminder) => reminder,
        };
        let saved = {
            let mut next = state.saved.clone();
            if let Some(id) = editor.id {
                next.update(id, Some(&editor.title), Some(reminder))?;
            } else {
                next.add(&editor.title, reminder)?;
            }
            persist(&self.host, &next)?;
            next
        };
        state.saved = saved;
        state.close_editor();
        let max = state.saved.todos.len().saturating_sub(view::VISIBLE_COUNT);
        state.scroll = state.scroll.min(max);
        self.mark_settings_dirty();
        Ok(())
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

fn persist_text(host: &Host, text: &str) -> Result<(), String> {
    host.store()
        .map_err(|error| error.to_string())?
        .set(STORE_KEY, text.as_bytes())
        .map_err(|error| error.to_string())
}

fn persist(host: &Host, saved: &Saved) -> Result<(), String> {
    persist_text(host, &saved.encode())
}

fn commit_saved<T>(
    ctx: &Context,
    edit: impl FnOnce(&mut Saved) -> Result<T, String>,
) -> Result<T, String> {
    let mut next = ctx
        .state
        .lock()
        .map_err(|_| "To-do state is unavailable".to_owned())?
        .saved
        .clone();
    let result = edit(&mut next)?;
    persist(&ctx.host, &next)?;
    let mut state = ctx
        .state
        .lock()
        .map_err(|_| "To-do state is unavailable".to_owned())?;
    state.saved = next;
    let max = state.saved.todos.len().saturating_sub(view::VISIBLE_COUNT);
    state.scroll = state.scroll.min(max);
    drop(state);
    ctx.mark_settings_dirty();
    Ok(result)
}

fn settings_controls(saved: &Saved, text: &Text) -> Vec<SettingsControl> {
    let (open, done) = saved.counts();
    vec![
        SettingsControl::Section(text.title.to_owned()),
        SettingsControl::GroupStart,
        SettingsControl::Label(locale::fill2(
            text.settings_summary,
            &open.to_string(),
            &done.to_string(),
        )),
        SettingsControl::Switch {
            key: "reminders".into(),
            label: text.settings_reminders.into(),
            value: saved.reminder_enabled,
            enabled: true,
        },
        SettingsControl::Label(text.settings_reminders_note.into()),
        SettingsControl::Stepper {
            key: "default_reminder".into(),
            label: text.settings_default_reminder.into(),
            value: f64::from(saved.default_reminder_minutes),
            minimum: 0.0,
            maximum: 1440.0,
            step: 15.0,
            enabled: saved.reminder_enabled,
        },
        SettingsControl::Label(text.settings_default_reminder_note.into()),
        SettingsControl::GroupEnd,
        SettingsControl::GroupStart,
        SettingsControl::Button {
            key: "open_page".into(),
            label: text.settings_open.into(),
            button: text.settings_open_button.into(),
            enabled: true,
        },
        SettingsControl::Button {
            key: "clear_completed".into(),
            label: text.settings_clear.into(),
            button: text.settings_clear_button.into(),
            enabled: done > 0,
        },
        SettingsControl::GroupEnd,
    ]
}

fn handle_settings_change(ctx: &Context, key: &str, value: &str) -> Result<(), String> {
    match key {
        "reminders" => {
            let enabled = match value {
                "true" => true,
                "false" => false,
                _ => return Err("Invalid reminder switch value".into()),
            };
            commit_saved(ctx, |saved| {
                saved.reminder_enabled = enabled;
                Ok(())
            })
        }
        "default_reminder" => {
            let value = value
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or("Invalid default reminder value")?;
            let minutes = (value / 15.0).round().clamp(0.0, 96.0) as u32 * 15;
            commit_saved(ctx, |saved| {
                saved.default_reminder_minutes = minutes;
                Ok(())
            })
        }
        "open_page" => ctx.page.show().map_err(|error| error.to_string()),
        "clear_completed" => commit_saved(ctx, |saved| {
            saved.clear_completed();
            Ok(())
        }),
        _ => Err("Unknown to-do setting".into()),
    }
}

impl Todo {
    fn new(host: Host) -> Result<Self, Error> {
        let language = host
            .system()
            .and_then(|system| system.current_language())
            .unwrap_or_else(|_| String::from("en_us"));
        let text = locale::text(&language);
        let page = host.surfaces()?.create(page_spec(text.title))?;
        let mut state = State::new(language);
        if let Ok(store) = host.store()
            && let Ok(Some(bytes)) = store.get(STORE_KEY)
        {
            match std::str::from_utf8(&bytes)
                .map_err(|_| "Saved to-dos are not UTF-8".to_owned())
                .and_then(Saved::decode)
            {
                Ok(saved) => state.saved = saved,
                Err(error) => host
                    .log()
                    .write(2, &format!("Cannot load saved to-dos: {error}")),
            }
        }
        let page_id = page.id();
        let ctx = Arc::new(Context {
            host: host.clone(),
            page,
            state: Mutex::new(state),
            settings_dirty: AtomicBool::new(false),
            settings_page: Mutex::new(None),
        });
        if let Ok(settings) = host.settings() {
            let controls = match ctx.state.lock() {
                Ok(state) => settings_controls(&state.saved, state.text()),
                Err(_) => Vec::new(),
            };
            if !controls.is_empty() {
                let weak: Weak<Context> = Arc::downgrade(&ctx);
                match settings.create_controls("todo", text.title, &controls, move |key, value| {
                    match weak.upgrade() {
                        Some(ctx) => handle_settings_change(&ctx, key, value),
                        None => Err("To-do is shutting down".into()),
                    }
                }) {
                    Ok(resource) => {
                        if let Ok(mut slot) = ctx.settings_page.lock() {
                            *slot = Some(resource);
                        }
                    }
                    Err(error) => {
                        host.log()
                            .write(2, &format!("To-do settings page unavailable: {error}"));
                    }
                }
            }
        }
        let events = host.events()?;
        let input_ctx = Arc::clone(&ctx);
        let input = events.subscribe(EVENT_INPUT, page_id, move |event| {
            input_ctx.handle_input(&event);
        })?;
        let visibility_ctx = Arc::clone(&ctx);
        let visibility = events.subscribe(EVENT_VISIBILITY, page_id, move |event| {
            if event.code == 0
                && let Ok(mut state) = visibility_ctx.state.lock()
            {
                state.close_editor();
                state.scroll = 0;
            }
        })?;
        let tick_ctx = Arc::clone(&ctx);
        let timer = events.timer(
            TimerSpecV2 {
                target: page_id,
                delay_ms: TICK_MS,
                interval_ms: TICK_MS,
                ..Default::default()
            },
            move |_| tick_ctx.poll(),
        )?;
        let mut callbacks = vec![input, visibility, timer];
        if let Ok(assistant) = host.assistant() {
            for (key, description, schema) in TOOLS {
                let tool_ctx = Arc::clone(&ctx);
                match assistant.register(key, description, schema, move |args| {
                    tool_call(&tool_ctx, key, args)
                }) {
                    Ok(resource) => callbacks.push(resource),
                    Err(error) => host.log().write(
                        2,
                        &format!("To-do assistant tool {key} unavailable: {error}"),
                    ),
                }
            }
        }
        Ok(Self {
            context: Some(ctx),
            callbacks,
        })
    }

    fn draw(&self, widget: WidgetId) -> Result<(), Error> {
        let Some(ctx) = &self.context else {
            return Err(Error::StaleHandle);
        };
        if widget != ctx.page.id() {
            return Err(Error::StaleHandle);
        }
        let (width, height) = ctx.page.logical_size();
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        ctx.refresh_language();
        ctx.refresh_settings_page_if_dirty();
        let now = ctx.now();
        let (regions, list) = {
            let mut state = ctx.state.lock().map_err(|_| Error::Internal)?;
            let (regions, actions) = view::regions(&state, width, height);
            state.regions = actions;
            let list = view::draw(&ctx.host, &state, width, height, now)?;
            (regions, list)
        };
        ctx.host.input()?.set_regions(ctx.page.id(), &regions)?;
        ctx.page.submit(list.finish())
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
    match Todo::new(host.clone()) {
        Ok(todo) => {
            // SAFETY: The checked output receives an owned instance until destroy is called.
            unsafe {
                *out = Box::into_raw(Box::new(todo)).cast();
            }
            PluginStatus::Ok
        }
        Err(error) => {
            host.log()
                .write(3, &format!("Cannot create built-in to-do: {error}"));
            PluginStatus::Internal
        }
    }
}

unsafe extern "C" fn shutdown(handle: *mut c_void) -> PluginStatus {
    if handle.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host passes the handle returned by `create` once per shutdown.
    let todo = unsafe { &mut *handle.cast::<Todo>() };
    todo.callbacks.clear();
    todo.context.take();
    PluginStatus::Ok
}

unsafe extern "C" fn destroy(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: `handle` came from `Box::into_raw` in `create` and is destroyed once.
    drop(unsafe { Box::from_raw(handle.cast::<Todo>()) });
}

unsafe extern "C" fn tick(handle: *mut c_void, widget: WidgetId, _: f64) -> PluginStatus {
    if handle.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host worker holds the live instance until it is joined before shutdown.
    let todo = unsafe { &*handle.cast::<Todo>() };
    let Some(ctx) = &todo.context else {
        return PluginStatus::StaleHandle;
    };
    if let Err(error) = todo.draw(widget) {
        ctx.host
            .log()
            .write(3, &format!("Built-in to-do tick failed: {error}"));
    }
    PluginStatus::Ok
}

impl Drop for Todo {
    fn drop(&mut self) {
        self.callbacks.clear();
        self.context.take();
    }
}

fn argument<'a>(args: &'a Json, name: &str) -> Option<&'a Json> {
    args.get(name).filter(|value| !matches!(value, Json::Null))
}

fn required_text(args: &Json, name: &str) -> Result<String, String> {
    args.get(name)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing text field: {name}"))
}

fn optional_text(args: &Json, name: &str) -> Result<Option<String>, String> {
    match argument(args, name) {
        None => Ok(None),
        Some(Json::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("Field {name} must be a string")),
    }
}

fn optional_bool(args: &Json, name: &str) -> Result<Option<bool>, String> {
    match argument(args, name) {
        None => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("Field {name} must be true or false")),
    }
}

fn optional_u64(args: &Json, name: &str) -> Result<Option<u64>, String> {
    match argument(args, name) {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("Field {name} must be a non-negative integer")),
    }
}

fn required_id(args: &Json) -> Result<u64, String> {
    optional_u64(args, "id")?
        .filter(|id| *id > 0)
        .ok_or_else(|| "id must be a positive integer".into())
}

fn due_reminder(
    args: &Json,
    now: LocalTime,
    default_minutes: u32,
) -> Result<Option<Option<LocalTime>>, String> {
    let remind_at = optional_text(args, "remind_at")?;
    let remind_in = optional_u64(args, "remind_in_minutes")?;
    if remind_at.is_some() && remind_in.is_some() {
        return Err("Use either remind_at or remind_in_minutes, not both".into());
    }
    if let Some(text) = remind_at {
        let parsed = state::parse_reminder(&text, now).map_err(|()| {
            "Invalid remind_at time. Use YYYY-MM-DD HH:MM, tomorrow 09:00 or 15m.".to_owned()
        })?;
        return Ok(Some(parsed));
    }
    if let Some(minutes) = remind_in {
        if minutes == 0 || minutes > MAX_REMINDER_MINUTES {
            return Err("remind_in_minutes must be between 1 and 525600".into());
        }
        let time = now
            .add_minutes(i64::try_from(minutes).map_err(|_| "Invalid reminder duration")?)
            .ok_or("Reminder time is out of range")?;
        return Ok(Some(Some(time)));
    }
    if default_minutes > 0 {
        let time = now
            .add_minutes(i64::from(default_minutes))
            .ok_or("Reminder time is out of range")?;
        return Ok(Some(Some(time)));
    }
    Ok(None)
}

fn json_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn todo_json(todo: &state::TodoItem, now: LocalTime) -> String {
    let reminder = todo
        .reminder
        .map(|value| json::string(&value.full()))
        .unwrap_or_else(|| "null".into());
    format!(
        "{{\"id\":{},\"title\":{},\"completed\":{},\"reminder\":{},\"notified\":{},\"overdue\":{}}}",
        todo.id,
        json::string(&todo.title),
        json_bool(todo.completed),
        reminder,
        json_bool(todo.notified),
        json_bool(todo.reminder.is_some_and(|value| value <= now) && !todo.completed)
    )
}

fn tool_call(ctx: &Context, tool: &str, args: &str) -> Result<String, String> {
    let args = json::parse(args).map_err(|error| format!("Invalid tool arguments: {error}"))?;
    if !matches!(args, Json::Object(_)) {
        return Err("Tool arguments must be an object".into());
    }
    let now = ctx.now();
    match tool {
        LIST_TOOL => {
            let filter = optional_text(&args, "filter")?.unwrap_or_else(|| "all".into());
            if !matches!(filter.as_str(), "all" | "open" | "done") {
                return Err("filter must be all, open or done".into());
            }
            let query = optional_text(&args, "query")?
                .unwrap_or_default()
                .to_lowercase();
            let limit = optional_u64(&args, "limit")?.unwrap_or(50).clamp(1, 100) as usize;
            let state = ctx
                .state
                .lock()
                .map_err(|_| "To-do state is unavailable".to_owned())?;
            let mut listed = Vec::new();
            for index in state.saved.ordered() {
                let todo = &state.saved.todos[index];
                if (filter == "open" && todo.completed)
                    || (filter == "done" && !todo.completed)
                    || (!query.is_empty() && !todo.title.to_lowercase().contains(&query))
                {
                    continue;
                }
                if listed.len() >= limit {
                    break;
                }
                listed.push(todo_json(todo, now));
            }
            let (open, done) = state.saved.counts();
            Ok(format!(
                "{{\"now\":{},\"open\":{},\"done\":{},\"todos\":[{}]}}",
                json::string(&now.full()),
                open,
                done,
                listed.join(",")
            ))
        }
        ADD_TOOL => {
            let title = required_text(&args, "title")?;
            let default = ctx
                .state
                .lock()
                .map_err(|_| "To-do state is unavailable".to_owned())?
                .saved
                .default_reminder_minutes;
            let reminder = due_reminder(&args, now, default)?.flatten();
            let id = commit_saved(ctx, |saved| saved.add(&title, reminder))?;
            let todo = {
                let state = ctx
                    .state
                    .lock()
                    .map_err(|_| "To-do state is unavailable".to_owned())?;
                state.saved.find(id).cloned()
            };
            Ok(format!(
                "{{\"added\":{},\"todo\":{}}}",
                json_bool(todo.is_some()),
                todo.as_ref()
                    .map(|todo| todo_json(todo, now))
                    .unwrap_or_else(|| "null".into())
            ))
        }
        UPDATE_TOOL => {
            let id = required_id(&args)?;
            let title = optional_text(&args, "title")?;
            let completed = optional_bool(&args, "completed")?;
            let reminder = due_reminder(&args, now, 0)?;
            if title.is_none() && completed.is_none() && reminder.is_none() {
                return Err(
                    "Provide at least one of title, completed, remind_at or remind_in_minutes"
                        .into(),
                );
            }
            commit_saved(ctx, |saved| {
                saved.update(id, title.as_deref(), reminder)?;
                if let Some(completed) = completed {
                    saved.set_completed(id, completed)?;
                }
                Ok(())
            })?;
            let todo = {
                let state = ctx
                    .state
                    .lock()
                    .map_err(|_| "To-do state is unavailable".to_owned())?;
                state
                    .saved
                    .find(id)
                    .cloned()
                    .ok_or("The task disappeared")?
            };
            Ok(format!(
                "{{\"updated\":true,\"todo\":{}}}",
                todo_json(&todo, now)
            ))
        }
        COMPLETE_TOOL => {
            let id = required_id(&args)?;
            let completed = optional_bool(&args, "completed")?.unwrap_or(true);
            commit_saved(ctx, |saved| saved.set_completed(id, completed))?;
            let todo = {
                let state = ctx
                    .state
                    .lock()
                    .map_err(|_| "To-do state is unavailable".to_owned())?;
                state
                    .saved
                    .find(id)
                    .cloned()
                    .ok_or("The task disappeared")?
            };
            Ok(format!(
                "{{\"updated\":true,\"todo\":{}}}",
                todo_json(&todo, now)
            ))
        }
        DELETE_TOOL => {
            let id = required_id(&args)?;
            commit_saved(ctx, |saved| saved.remove(id))?;
            Ok(format!("{{\"deleted\":true,\"id\":{id}}}"))
        }
        _ => Err(format!("Unknown to-do tool: {tool}")),
    }
}
