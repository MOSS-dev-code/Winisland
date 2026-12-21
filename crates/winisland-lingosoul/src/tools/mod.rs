// Modified by MOSS-dev-code, 2026-12;
mod agent;
mod weather;
mod web;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use winisland_core::assistant::AssistantCommand;

use crate::{AgentSettings, AssistantSettings, Event, LlmSettings, SharedHost, memory::Memory};

#[derive(Clone, Deserialize)]
pub(crate) struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

#[derive(Clone, Copy)]
struct WindowFrame {
    width: f64,
    height: f64,
}

/// Window geometry from the latest CUA observation, so relative points reach the helper as pixels.
#[derive(Default)]
struct ComputerUseFrames {
    frames: Mutex<HashMap<(String, String), WindowFrame>>,
}

impl ComputerUseFrames {
    fn clear(&self) {
        if let Ok(mut frames) = self.frames.lock() {
            frames.clear();
        }
    }

    fn observe(&self, method: &str, params: &Value, result: &Value) {
        let app = params
            .get("appHandle")
            .and_then(Value::as_str)
            .or_else(|| result.get("appHandle").and_then(Value::as_str));
        let Some(app) = app else {
            return;
        };
        match method {
            "listWindows" => {
                if let Some(windows) = result.as_array() {
                    self.observe_windows(app, windows);
                } else if let Some(windows) = result.get("windows").and_then(Value::as_array) {
                    self.observe_windows(app, windows);
                }
            }
            "getState" => {
                if let Some(windows) = result.get("windows").and_then(Value::as_array) {
                    self.observe_windows(app, windows);
                }
            }
            "screenshot" => {
                if let Some(window) = result.get("windowId").and_then(Value::as_str) {
                    self.observe_window(app, window, result.get("bounds"));
                }
            }
            _ => {}
        }
    }

    fn observe_windows(&self, app: &str, windows: &[Value]) {
        for window in windows {
            let Some(window_id) = window.get("windowId").and_then(Value::as_str) else {
                continue;
            };
            self.observe_window(app, window_id, window.get("bounds"));
        }
    }

    fn observe_window(&self, app: &str, window: &str, bounds: Option<&Value>) {
        let Some(bounds) = bounds else {
            return;
        };
        let width = bounds.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let height = bounds.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        if let Ok(mut frames) = self.frames.lock() {
            frames.insert(
                (app.to_owned(), window.to_owned()),
                WindowFrame { width, height },
            );
        }
    }

    /// The helper's native protocol takes window pixels; convert the model's thousandths once.
    fn absolute(&self, method: &str, params: &mut Value) -> Result<(), String> {
        if !matches!(method, "click" | "mouseMove" | "scroll" | "drag") {
            return Ok(());
        }
        let Some(object) = params.as_object_mut() else {
            return Ok(());
        };
        if object.get("relative").and_then(Value::as_bool) != Some(true) {
            return Ok(());
        }
        let app = object
            .get("appHandle")
            .and_then(Value::as_str)
            .ok_or("Missing appHandle for coordinate input")?;
        let window = object
            .get("windowId")
            .and_then(Value::as_str)
            .ok_or("Missing windowId for coordinate input")?;
        let frame = {
            let frames = self
                .frames
                .lock()
                .map_err(|_| "Computer Use window geometry is unavailable")?;
            frames
                .get(&(app.to_owned(), window.to_owned()))
                .copied()
                .ok_or("Read fresh window state before coordinate input")?
        };
        let keys: &[&str] = if method == "drag" {
            &["fromX", "fromY", "toX", "toY"]
        } else {
            &["x", "y"]
        };
        for key in keys {
            let value = object
                .get(*key)
                .and_then(Value::as_f64)
                .ok_or_else(|| format!("Missing coordinate: {key}"))?;
            if !(0.0..=999.0).contains(&value) {
                return Err(format!("{key} must be from 0 to 999"));
            }
            let extent = if matches!(*key, "x" | "fromX" | "toX") {
                frame.width
            } else {
                frame.height
            };
            let pixel = (value / 1000.0 * extent).min((extent - 1.0).max(0.0));
            object.insert((*key).to_owned(), json!(pixel));
        }
        object.remove("relative");
        Ok(())
    }
}

pub(crate) struct Tools {
    host: SharedHost,
    client: reqwest::Client,
    catalog: Vec<ToolSpec>,
    agent: agent::AgentTools,
    policy: AssistantSettings,
    plugins: Option<Value>,
    plugin_routes: HashMap<String, String>,
    coordinates: ComputerUseFrames,
    llm: LlmSettings,
    memory: Arc<Memory>,
    question: Mutex<String>,
}

impl Tools {
    pub fn reset(&self) -> Result<(), String> {
        self.agent.reset()?;
        self.coordinates.clear();
        if let Ok(mut question) = self.question.lock() {
            question.clear();
        }
        Ok(())
    }

    pub fn new(
        host: SharedHost,
        client: reqwest::Client,
        settings: AgentSettings,
        policy: AssistantSettings,
        llm: LlmSettings,
        memory: Arc<Memory>,
    ) -> Result<Self, String> {
        let catalog = serde_json::from_str(include_str!("../../resources/tools.json"))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            host,
            client,
            catalog,
            agent: agent::AgentTools::new(settings),
            policy,
            plugins: None,
            plugin_routes: HashMap::new(),
            coordinates: ComputerUseFrames::default(),
            llm,
            memory,
            question: Mutex::new(String::new()),
        })
    }

    pub fn set_question(&self, text: &str) {
        if let Ok(mut question) = self.question.lock() {
            *question = text.to_owned();
        }
    }

    pub async fn refresh_plugins(&mut self) {
        self.plugins = self
            .request(json!({"request": "plugins"}), Duration::from_secs(2))
            .await
            .ok();
        self.plugin_routes.clear();
        if let Some(plugins) = &self.plugins {
            for (index, tool) in plugins["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(id) = tool["name"].as_str() {
                    self.plugin_routes
                        .insert(format!("plugin_{index}"), id.to_owned());
                }
            }
        }
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<_> = self
            .catalog
            .iter()
            .filter(|tool| match tool.name.as_str() {
                "read" | "write" | "update" | "execute" => self.agent.available(&tool.name),
                "media_control" | "media_status" | "seek_media" => self.policy.allow_media_tools,
                "clipboard_read" | "clipboard_write" => self.policy.allow_clipboard_tools,
                "computer_use" => self.policy.allow_computer_use,
                "web_search" | "web_fetch" => self.policy.allow_web_tools,
                "remember" => self.policy.memory_enabled,
                _ => true,
            })
            .cloned()
            .collect();
        if !self.agent.settings().allow_write
            && let Some(update) = specs.iter_mut().find(|tool| tool.name == "update")
        {
            update.schema["properties"]["operation"]["enum"] = json!(["preview"]);
        }
        if !self.policy.allow_computer_screenshots
            && let Some(tool) = specs.iter_mut().find(|tool| tool.name == "computer_use")
            && let Some(methods) = tool
                .schema
                .pointer_mut("/properties/method/enum")
                .and_then(Value::as_array_mut)
        {
            methods.retain(|method| method.as_str() != Some("screenshot"));
        }
        if !self.policy.allow_computer_system_input
            && let Some(tool) = specs.iter_mut().find(|tool| tool.name == "computer_use")
        {
            if let Some(methods) = tool
                .schema
                .pointer_mut("/properties/method/enum")
                .and_then(Value::as_array_mut)
            {
                methods.retain(|method| method.as_str() != Some("scroll"));
            }
            if let Some(properties) = tool
                .schema
                .pointer_mut("/properties")
                .and_then(Value::as_object_mut)
            {
                properties.remove("useSystemInput");
            }
        }
        if let Some(plugins) = &self.plugins {
            specs.push(ToolSpec {
                name: "list_plugins".into(), description: "List installed WinIsland plugins, commands, tools, and their visible activities.".into(),
                schema: json!({"type": "object", "properties": {}}),
            });
            let commands: Vec<_> = plugins["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|command| command["id"].as_str())
                .collect();
            if !commands.is_empty() {
                specs.push(ToolSpec {
                    name: "run_plugin_command".into(), description: "Run an available WinIsland plugin command.".into(),
                    schema: json!({"type": "object", "properties": {"command": {"type": "string", "enum": commands}}, "required": ["command"]}),
                });
            }
            for (name, id) in &self.plugin_routes {
                if let Some(tool) = plugins["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|tool| tool["name"].as_str() == Some(id))
                {
                    specs.push(ToolSpec {
                        name: name.clone(),
                        description: format!(
                            "[WinIsland plugin] {}",
                            tool["description"].as_str().unwrap_or_default()
                        ),
                        schema: tool
                            .get("schema")
                            .filter(|value| value.is_object())
                            .cloned()
                            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                    });
                }
            }
        }
        specs
    }

    pub async fn call(
        &self,
        name: &str,
        args: &Value,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        match name {
            "read" | "write" | "update" | "execute" => self.agent.call(name, args, cancel).await,
            "set_timer" => {
                let seconds = args.get("seconds").and_then(Value::as_u64).ok_or("Missing timer duration")?;
                if seconds > 86_400 { return Err("The timer cannot exceed 24 hours".into()); }
                self.host.emit(Event::Command(AssistantCommand::Timer(seconds)));
                Ok(json!({"seconds": seconds, "cancelled": seconds == 0}))
            }
            "get_weather" => weather::get(&self.client, args.get("city").and_then(Value::as_str).unwrap_or_default(), &self.host.language()).await,
            "open_app" => {
                let query = required_text(args, "name")?.to_owned();
                let host = self.host.clone();
                tokio::task::spawn_blocking(move || host.open_app(&query).map(|name| json!({"opened": name})))
                    .await.map_err(|error| error.to_string())?
            }
            "open_url" => {
                let url = reqwest::Url::parse(required_text(args, "url")?).map_err(|error| error.to_string())?;
                if !matches!(url.scheme(), "http" | "https") { return Err("Only HTTP and HTTPS URLs may be opened".into()); }
                let host = self.host.clone();
                tokio::task::spawn_blocking(move || host.open_url(url.as_str()).map(|()| json!({"opened": url.as_str()})))
                    .await.map_err(|error| error.to_string())?
            }
            "web_search" => {
                if !self.policy.allow_web_tools {
                    return Err("Web search and fetch are disabled in 550W·MOSS settings".into());
                }
                let question = self
                    .question
                    .lock()
                    .map(|question| question.clone())
                    .unwrap_or_default();
                web::search(&self.client, &self.llm, args, &question).await
            }
            "web_fetch" => {
                if !self.policy.allow_web_tools {
                    return Err("Web search and fetch are disabled in 550W·MOSS settings".into());
                }
                web::fetch(&self.client, &self.llm, args).await
            }
            "remember" => {
                if !self.policy.memory_enabled {
                    return Err("Memory is disabled in 550W·MOSS settings".into());
                }
                self.memory.remember(args)
            }
            "media_control" => {
                if !self.policy.allow_media_tools {
                    return Err("Media tools are disabled in 550W·MOSS settings".into());
                }
                let action = required_text(args, "action")?.to_owned();
                let percent = args.get("percent").and_then(Value::as_u64);
                if args.get("percent").is_some() && percent.is_none_or(|value| value > 100) {
                    return Err("Volume percent must be an integer from 0 to 100".into());
                }
                let host = self.host.clone();
                tokio::task::spawn_blocking(move || host.media_control(&action, percent).map(|()| json!({"action": action, "percent": percent})))
                    .await.map_err(|error| error.to_string())?
            }
            "media_status" => {
                if !self.policy.allow_media_tools {
                    return Err("Media tools are disabled in 550W·MOSS settings".into());
                }
                self.host.media_status()
            }
            "seek_media" => {
                if !self.policy.allow_media_tools {
                    return Err("Media tools are disabled in 550W·MOSS settings".into());
                }
                let fields = ["position_seconds", "percent", "relative_seconds"];
                let provided: Vec<_> = fields
                    .iter()
                    .copied()
                    .filter(|field| args.get(*field).is_some())
                    .collect();
                if provided.len() != 1 {
                    return Err(
                        "Provide exactly one of position_seconds, percent or relative_seconds"
                            .into(),
                    );
                }
                let field = provided[0];
                let value = args
                    .get(field)
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| format!("{field} must be a finite number"))?;
                let status = self.host.media_status()?;
                let position = status.get("position_seconds").and_then(Value::as_f64);
                let duration = status
                    .get("duration_seconds")
                    .and_then(Value::as_f64)
                    .filter(|duration| *duration > 0.0);
                let target = match field {
                    "position_seconds" => value,
                    "percent" => {
                        if !(0.0..=100.0).contains(&value) {
                            return Err("percent must be between 0 and 100".into());
                        }
                        duration.ok_or("The track duration is unknown, so percent cannot be used")?
                            * value
                            / 100.0
                    }
                    "relative_seconds" => {
                        position.ok_or("The current playback position is unavailable")? + value
                    }
                    _ => 0.0,
                };
                let target = if let Some(duration) = duration {
                    target.clamp(0.0, duration)
                } else if target < 0.0 {
                    return Err("The target position cannot be negative".into());
                } else {
                    target
                };
                let result = self.host.media_seek(target)?;
                Ok(json!({
                    "requested_seconds": target,
                    "previous_position_seconds": position,
                    "duration_seconds": duration,
                    "result": result,
                }))
            }
            "clipboard_read" => {
                if !self.policy.allow_clipboard_tools {
                    return Err("Clipboard tools are disabled in 550W·MOSS settings".into());
                }
                let max_chars = match args.get("max_chars") {
                    None => 4000,
                    Some(value) => value
                        .as_u64()
                        .filter(|value| (1..=20_000).contains(value))
                        .ok_or("max_chars must be an integer from 1 to 20000")?
                        as usize,
                };
                let text = self.host.clipboard_read(max_chars)?;
                Ok(json!({"text": text, "chars": text.chars().count()}))
            }
            "clipboard_write" => {
                if !self.policy.allow_clipboard_tools {
                    return Err("Clipboard tools are disabled in 550W·MOSS settings".into());
                }
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .ok_or("Missing text field: text")?;
                if text.chars().count() > 20_000 {
                    return Err("Clipboard text cannot exceed 20000 characters".into());
                }
                self.host.clipboard_write(text)?;
                Ok(json!({"written": true, "chars": text.chars().count()}))
            }
            "computer_use" => {
                if !self.policy.allow_computer_use {
                    return Err("Computer Use is disabled in 550W·MOSS settings".into());
                }
                let method = required_text(args, "method")?.to_owned();
                if method == "screenshot" && !self.policy.allow_computer_screenshots {
                    return Err("Computer screenshots are disabled in 550W·MOSS settings".into());
                }
                if !self.policy.allow_computer_system_input {
                    if method == "scroll" {
                        return Err(
                            "System mouse input is disabled in 550W·MOSS settings. Enable system input to use scroll."
                                .into(),
                        );
                    }
                    if computer_argument(args, "useSystemInput", "use_system_input")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        return Err(
                            "System mouse and keyboard input is disabled in 550W·MOSS settings".into(),
                        );
                    }
                }
                let mut params = computer_use_params(&method, args)?;
                self.coordinates.absolute(&method, &mut params)?;
                self.host
                    .set_computer_use_animations(self.policy.allow_computer_animations);
                let host = self.host.clone();
                let observed_method = method.clone();
                let observed_params = params.clone();
                let result = tokio::task::spawn_blocking(move || host.computer_use(&method, params))
                    .await
                    .map_err(|error| error.to_string())?;
                if let Ok(value) = &result {
                    self.coordinates
                        .observe(&observed_method, &observed_params, value);
                }
                result
            }
            "list_plugins" => self.plugins.clone().ok_or_else(|| "The plugin catalog is unavailable".into()),
            "run_plugin_command" => self.request(json!({"request": "plugin_command", "command": required_text(args, "command")?}), Duration::from_secs(10)).await,
            _ => {
                let tool = self.plugin_routes.get(name).ok_or_else(|| format!("Unknown tool: {name}"))?;
                self.request(json!({"request": "plugin_call", "tool": tool, "args": args}), Duration::from_secs(30)).await
            }
        }
    }

    async fn request(&self, body: Value, timeout: Duration) -> Result<Value, String> {
        let response = tokio::time::timeout(timeout, self.host.request(body))
            .await
            .map_err(|_| "WinIsland did not respond in time")?
            .map_err(|_| "The WinIsland request was cancelled")?;
        if response.get("ok").and_then(Value::as_bool) == Some(false) {
            Err(response
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("The plugin request failed")
                .into())
        } else {
            Ok(response)
        }
    }
}

fn required_text<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("Missing text field: {field}"))
}

fn computer_argument<'a>(args: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    args.get(camel).or_else(|| args.get(snake))
}

fn computer_text(args: &Value, camel: &str, snake: &str) -> Result<String, String> {
    computer_argument(args, camel, snake)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing text field: {camel}"))
}

fn computer_optional_text(
    args: &Value,
    camel: &str,
    snake: &str,
) -> Result<Option<String>, String> {
    match computer_argument(args, camel, snake) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("Field {camel} must be a string")),
    }
}

fn computer_optional_bool(args: &Value, camel: &str, snake: &str) -> Result<Option<bool>, String> {
    match computer_argument(args, camel, snake) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("Field {camel} must be true or false")),
    }
}

fn computer_integer(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|number| number.is_finite() && *number >= 0.0 && number.fract() == 0.0)
                .map(|number| number as u64)
        })
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

fn computer_optional_integer(
    args: &Value,
    camel: &str,
    snake: &str,
    minimum: u64,
    maximum: u64,
) -> Result<Option<u64>, String> {
    match computer_argument(args, camel, snake) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => computer_integer(value)
            .filter(|number| (minimum..=maximum).contains(number))
            .map(Some)
            .ok_or_else(|| format!("Field {camel} must be an integer from {minimum} to {maximum}")),
    }
}

fn computer_modifiers(args: &Value) -> Result<Option<Vec<String>>, String> {
    match computer_argument(args, "modifiers", "modifiers") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "modifiers must contain only strings".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err("modifiers must be an array of strings".into()),
    }
}

fn computer_pointer(params: &mut Map<String, Value>, args: &Value) -> Result<(), String> {
    if let Some(button) = computer_optional_text(args, "mouseButton", "mouse_button")? {
        if !matches!(button.as_str(), "left" | "right" | "middle") {
            return Err("mouseButton must be left, right or middle".into());
        }
        params.insert("mouseButton".into(), Value::String(button));
    }
    if let Some(count) = computer_optional_integer(args, "clickCount", "click_count", 1, 2)? {
        params.insert("clickCount".into(), json!(count));
    }
    if let Some(hold) = computer_optional_integer(args, "holdMs", "hold_ms", 0, 5000)? {
        params.insert("holdMs".into(), json!(hold));
    }
    if let Some(modifiers) = computer_modifiers(args)? {
        params.insert("modifiers".into(), json!(modifiers));
    }
    Ok(())
}

fn computer_snapshot(params: &mut Map<String, Value>, args: &Value) -> Result<(), String> {
    params.insert(
        "appHandle".into(),
        json!(computer_text(args, "appHandle", "app_handle")?),
    );
    params.insert(
        "windowId".into(),
        json!(computer_text(args, "windowId", "window_id")?),
    );
    params.insert(
        "snapshotId".into(),
        json!(computer_text(args, "snapshotId", "snapshot_id")?),
    );
    params.insert(
        "elementId".into(),
        json!(computer_text(args, "elementId", "element_id")?),
    );
    Ok(())
}

fn computer_relative_point(args: &Value, camel: &str, snake: &str) -> Result<u64, String> {
    computer_argument(args, camel, snake)
        .and_then(computer_integer)
        .filter(|value| *value <= 999)
        .ok_or_else(|| format!("Field {camel} must be an integer from 0 to 999"))
}

fn computer_signed_integer(
    args: &Value,
    camel: &str,
    snake: &str,
    minimum: i64,
    maximum: i64,
) -> Result<Option<i64>, String> {
    let Some(value) = computer_argument(args, camel, snake) else {
        return Ok(None);
    };
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    let number = value
        .as_i64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|number| number.is_finite() && number.fract() == 0.0)
                .map(|number| number as i64)
        })
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()));
    number
        .filter(|number| (minimum..=maximum).contains(number))
        .map(Some)
        .ok_or_else(|| format!("Field {camel} must be an integer from {minimum} to {maximum}"))
}

fn computer_system_input(params: &mut Map<String, Value>, args: &Value) -> Result<(), String> {
    match computer_argument(args, "useSystemInput", "use_system_input") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Bool(value)) => {
            params.insert("useSystemInput".into(), Value::Bool(*value));
            Ok(())
        }
        Some(_) => Err("useSystemInput must be true or false".into()),
    }
}

fn computer_direction(args: &Value) -> Result<String, String> {
    let direction = computer_text(args, "direction", "direction")?;
    if !matches!(direction.as_str(), "down" | "up") {
        return Err("direction must be down or up".into());
    }
    Ok(direction)
}

fn computer_use_params(method: &str, args: &Value) -> Result<Value, String> {
    let mut params = Map::new();
    match method {
        "getCapabilities" | "listApps" => {}
        "findApps" => {
            params.insert(
                "query".into(),
                computer_optional_text(args, "query", "query")?
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            params.insert("maxAppMatches".into(), json!(20));
        }
        "getApp" => {
            params.insert(
                "selector".into(),
                json!(computer_text(args, "selector", "selector")?),
            );
        }
        "listWindows" | "launchApp" | "activate" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
        }
        "show" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
        }
        "screenshot" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            params.insert(
                "windowId".into(),
                json!(computer_text(args, "windowId", "window_id")?),
            );
        }
        "getState" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
            params.insert(
                "maxElements".into(),
                json!(
                    computer_optional_integer(args, "maxElements", "max_elements", 1, 10_000)?
                        .unwrap_or(800)
                ),
            );
            params.insert(
                "maxDepth".into(),
                json!(
                    computer_optional_integer(args, "maxDepth", "max_depth", 1, 100)?.unwrap_or(16)
                ),
            );
            for (key, snake) in [
                ("includeMenus", "include_menus"),
                ("details", "details"),
                ("showDiff", "show_diff"),
            ] {
                if let Some(value) = computer_optional_bool(args, key, snake)? {
                    params.insert(key.into(), Value::Bool(value));
                }
            }
        }
        "listActions" | "invoke" => {
            computer_snapshot(&mut params, args)?;
        }
        "getActionSchema" => {
            params.insert(
                "action".into(),
                json!(computer_text(args, "action", "action")?),
            );
        }
        "setValue" => {
            computer_snapshot(&mut params, args)?;
            let value = computer_argument(args, "value", "value")
                .cloned()
                .ok_or("Missing field: value")?;
            params.insert("value".into(), value);
        }
        "selectText" => {
            computer_snapshot(&mut params, args)?;
            params.insert("text".into(), json!(computer_text(args, "text", "text")?));
            for (key, snake) in [
                ("prefix", "prefix"),
                ("suffix", "suffix"),
                ("selectionType", "selection_type"),
            ] {
                if let Some(value) = computer_optional_text(args, key, snake)? {
                    if key == "selectionType"
                        && !matches!(value.as_str(), "text" | "cursor_before" | "cursor_after")
                    {
                        return Err(
                            "selectionType must be text, cursor_before or cursor_after".into()
                        );
                    }
                    params.insert(key.into(), Value::String(value));
                }
            }
        }
        "performAction" => {
            computer_snapshot(&mut params, args)?;
            params.insert(
                "action".into(),
                json!(computer_text(args, "action", "action")?),
            );
            if let Some(argument) = computer_argument(args, "argument", "argument").cloned() {
                params.insert("argument".into(), argument);
            }
        }
        "click" | "mouseMove" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            params.insert(
                "windowId".into(),
                json!(computer_text(args, "windowId", "window_id")?),
            );
            if method == "click" {
                computer_pointer(&mut params, args)?;
            }
            computer_system_input(&mut params, args)?;
            if let Some(element) = computer_optional_text(args, "elementId", "element_id")? {
                params.insert(
                    "snapshotId".into(),
                    json!(computer_text(args, "snapshotId", "snapshot_id")?),
                );
                params.insert("elementId".into(), Value::String(element));
            } else {
                let relative = computer_optional_bool(args, "relative", "relative")?;
                if relative != Some(true) {
                    return Err(format!(
                        "{method} requires an elementId and snapshotId, or relative=true with x and y from 0 to 999"
                    ));
                }
                if let Some(snapshot) = computer_optional_text(args, "snapshotId", "snapshot_id")? {
                    params.insert("snapshotId".into(), Value::String(snapshot));
                }
                params.insert("relative".into(), Value::Bool(true));
                params.insert("x".into(), json!(computer_relative_point(args, "x", "x")?));
                params.insert("y".into(), json!(computer_relative_point(args, "y", "y")?));
            }
        }
        "typeText" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
            params.insert("text".into(), json!(computer_text(args, "text", "text")?));
        }
        "pressKey" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
            params.insert("key".into(), json!(computer_text(args, "key", "key")?));
            if let Some(modifiers) = computer_modifiers(args)? {
                params.insert("modifiers".into(), json!(modifiers));
            }
            computer_system_input(&mut params, args)?;
        }
        "toggleMouse" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            params.insert(
                "windowId".into(),
                json!(computer_text(args, "windowId", "window_id")?),
            );
            let button = computer_text(args, "mouseButton", "mouse_button")?;
            if !matches!(button.as_str(), "left" | "right" | "middle") {
                return Err("mouseButton must be left, right or middle".into());
            }
            params.insert("mouseButton".into(), Value::String(button));
            params.insert("direction".into(), Value::String(computer_direction(args)?));
            computer_system_input(&mut params, args)?;
        }
        "sendKeyEvent" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
            params.insert("key".into(), json!(computer_text(args, "key", "key")?));
            params.insert("direction".into(), Value::String(computer_direction(args)?));
            computer_system_input(&mut params, args)?;
        }
        "scroll" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            params.insert(
                "windowId".into(),
                json!(computer_text(args, "windowId", "window_id")?),
            );
            if let Some(snapshot) = computer_optional_text(args, "snapshotId", "snapshot_id")? {
                params.insert("snapshotId".into(), Value::String(snapshot));
            }
            if computer_optional_bool(args, "relative", "relative")? != Some(true) {
                return Err("scroll requires relative=true with x and y from 0 to 999".into());
            }
            params.insert("relative".into(), Value::Bool(true));
            params.insert("x".into(), json!(computer_relative_point(args, "x", "x")?));
            params.insert("y".into(), json!(computer_relative_point(args, "y", "y")?));
            params.insert(
                "deltaLinesX".into(),
                json!(
                    computer_signed_integer(args, "deltaLinesX", "delta_lines_x", -10, 10)?
                        .unwrap_or(0)
                ),
            );
            params.insert(
                "deltaLinesY".into(),
                json!(
                    computer_signed_integer(args, "deltaLinesY", "delta_lines_y", -10, 10)?
                        .unwrap_or(0)
                ),
            );
        }
        "drag" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            params.insert(
                "windowId".into(),
                json!(computer_text(args, "windowId", "window_id")?),
            );
            if let Some(button) = computer_optional_text(args, "mouseButton", "mouse_button")? {
                if !matches!(button.as_str(), "left" | "right" | "middle") {
                    return Err("mouseButton must be left, right or middle".into());
                }
                params.insert("mouseButton".into(), Value::String(button));
            }
            if let Some(modifiers) = computer_modifiers(args)? {
                params.insert("modifiers".into(), json!(modifiers));
            }
            if let Some(snapshot) = computer_optional_text(args, "snapshotId", "snapshot_id")? {
                params.insert("snapshotId".into(), Value::String(snapshot));
            }
            if computer_optional_bool(args, "relative", "relative")? != Some(true) {
                return Err("drag requires relative=true with coordinates from 0 to 999".into());
            }
            params.insert("relative".into(), Value::Bool(true));
            for (key, snake) in [
                ("fromX", "from_x"),
                ("fromY", "from_y"),
                ("toX", "to_x"),
                ("toY", "to_y"),
            ] {
                params.insert(
                    key.into(),
                    json!(computer_relative_point(args, key, snake)?),
                );
            }
            params.insert("durationMs".into(), json!(400));
            params.insert("steps".into(), json!(20));
            computer_system_input(&mut params, args)?;
        }
        "paste" => {
            params.insert(
                "appHandle".into(),
                json!(computer_text(args, "appHandle", "app_handle")?),
            );
            if let Some(window) = computer_optional_text(args, "windowId", "window_id")? {
                params.insert("windowId".into(), Value::String(window));
            }
            params.insert("text".into(), json!(computer_text(args, "text", "text")?));
            if let Some(format) = computer_optional_text(args, "format", "format")? {
                if !matches!(format.as_str(), "text" | "html") {
                    return Err("format must be text or html".into());
                }
                params.insert("format".into(), Value::String(format));
            }
            params.insert("maxClipboardBytes".into(), json!(33_554_432));
            params.insert("pasteReadTimeoutMs".into(), json!(1_000));
            params.insert("maxElements".into(), json!(800));
            params.insert("maxDepth".into(), json!(16));
        }
        _ => return Err(format!("Unsupported Computer Use method: {method}")),
    }
    Ok(Value::Object(params))
}
