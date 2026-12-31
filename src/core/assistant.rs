// Modified by MOSS-dev-code, 2026-12;
use std::collections::HashMap;
#[cfg(feature = "lingosoul")]
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
#[cfg(feature = "lingosoul")]
use winisland_core::assistant::ModelState;
pub use winisland_core::assistant::{
    AssistantCommand, AssistantMode, AssistantProgress, AssistantSnapshot, AssistantState,
    ChatMessage, VoiceprintStatus,
};
use winisland_core::assistant::{AssistantInput, AssistantStatus, ChatAttachment};

#[derive(Default)]
struct Chat {
    revision: u64,
    messages: Vec<ChatMessage>,
}

pub struct AssistantRequest {
    pub id: u64,
    pub body: Value,
}

#[derive(Default)]
struct Shared {
    snapshot: Mutex<AssistantSnapshot>,
    commands: Mutex<Vec<AssistantCommand>>,
    requests: Mutex<Vec<AssistantRequest>>,
    replies: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    chat: Mutex<Chat>,
    voice_transcripts: Mutex<Vec<String>>,
    progress: Mutex<Option<AssistantProgress>>,
    input: Mutex<Option<mpsc::UnboundedSender<AssistantInput>>>,
    status: Mutex<AssistantStatus>,
    status_revision: AtomicU64,
    #[cfg(feature = "lingosoul")]
    generation: AtomicU64,
    #[cfg(feature = "lingosoul")]
    next_request: AtomicU64,
}

static SHARED: LazyLock<Arc<Shared>> = LazyLock::new(|| Arc::new(Shared::default()));

#[cfg(feature = "lingosoul")]
pub fn assistant_status() -> AssistantStatus {
    SHARED
        .status
        .lock()
        .map(|status| status.clone())
        .unwrap_or_default()
}

pub fn status_revision() -> u64 {
    SHARED.status_revision.load(Ordering::Acquire)
}

impl Shared {
    fn update_status(&self, edit: impl FnOnce(&mut AssistantStatus)) {
        let changed = self.status.lock().is_ok_and(|mut status| {
            let previous = status.clone();
            edit(&mut status);
            *status != previous
        });
        if changed {
            self.status_revision.fetch_add(1, Ordering::AcqRel);
            crate::platform::wake();
        }
    }

    fn send(&self, input: AssistantInput) -> bool {
        self.input.lock().is_ok_and(|sender| {
            sender
                .as_ref()
                .is_some_and(|sender| sender.send(input).is_ok())
        })
    }
}

#[cfg(feature = "lingosoul")]
#[derive(Default)]
struct Runtime {
    enabled: bool,
    assistant: Option<winisland_lingosoul::Assistant>,
}

pub struct AssistantLink {
    shared: Arc<Shared>,
    #[cfg(feature = "lingosoul")]
    runtime: Runtime,
}

impl AssistantLink {
    pub fn start() -> Self {
        #[cfg(feature = "lingosoul")]
        let mode =
            winisland_lingosoul::Settings::load(&crate::core::lingosoul_config::config_path())
                .map(|settings| settings.assistant.default_mode)
                .unwrap_or_default();
        #[cfg(not(feature = "lingosoul"))]
        let mode = AssistantMode::default();
        if let Ok(mut snapshot) = SHARED.snapshot.lock() {
            snapshot.mode = mode;
        }
        Self {
            shared: Arc::clone(&SHARED),
            #[cfg(feature = "lingosoul")]
            runtime: Runtime::default(),
        }
    }

    pub fn snapshot(&self) -> AssistantSnapshot {
        self.shared
            .snapshot
            .lock()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default()
    }

    pub fn take_commands(&self) -> Vec<AssistantCommand> {
        self.shared
            .commands
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }

    pub fn take_requests(&self) -> Vec<AssistantRequest> {
        self.shared
            .requests
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }

    pub fn request_pending(&self, id: u64) -> bool {
        self.shared
            .replies
            .lock()
            .is_ok_and(|replies| replies.get(&id).is_some_and(|reply| !reply.is_closed()))
    }

    pub fn is_connected(&self) -> bool {
        self.shared
            .input
            .lock()
            .is_ok_and(|sender| sender.as_ref().is_some_and(|sender| !sender.is_closed()))
    }

    pub fn chat_revision(&self) -> u64 {
        self.shared.chat.lock().map_or(0, |chat| chat.revision)
    }

    pub fn has_messages(&self) -> bool {
        self.shared
            .chat
            .lock()
            .is_ok_and(|chat| !chat.messages.is_empty())
    }

    pub fn chat(&self) -> Vec<ChatMessage> {
        self.shared
            .chat
            .lock()
            .map(|chat| chat.messages.clone())
            .unwrap_or_default()
    }

    pub fn take_voice_transcripts(&self) -> Vec<String> {
        self.shared
            .voice_transcripts
            .lock()
            .map(|mut transcripts| std::mem::take(&mut *transcripts))
            .unwrap_or_default()
    }

    pub fn progress(&self) -> Option<AssistantProgress> {
        self.shared
            .progress
            .lock()
            .ok()
            .and_then(|progress| progress.clone())
    }

    pub fn ask(&self, text: &str, attachments: &[ChatAttachment]) -> bool {
        self.shared.send(AssistantInput::Ask {
            text: text.to_owned(),
            attachments: attachments.to_vec(),
        })
    }
    pub fn ask_voice(&self, text: &str, attachments: &[ChatAttachment]) -> bool {
        self.shared.send(AssistantInput::AskVoice {
            text: text.to_owned(),
            attachments: attachments.to_vec(),
        })
    }
    pub fn clear(&self) -> bool {
        self.shared.send(AssistantInput::Clear)
    }
    pub fn listen(&self) -> bool {
        self.shared.send(AssistantInput::Listen)
    }
    pub fn cancel(&self) -> bool {
        self.shared.send(AssistantInput::Cancel)
    }
    pub fn set_panel_open(&self, open: bool) -> bool {
        self.shared.send(AssistantInput::Panel(open))
    }
    pub fn set_mode(&self, mode: AssistantMode) -> bool {
        self.shared.send(AssistantInput::SetMode(mode))
    }
    pub fn set_retention(&self, days: u64) -> bool {
        self.shared.send(AssistantInput::Retention(days))
    }
    pub fn enroll_voiceprint(&self) -> bool {
        self.shared.send(AssistantInput::EnrollVoiceprint)
    }
    pub fn cancel_voiceprint(&self) -> bool {
        self.shared.send(AssistantInput::CancelVoiceprint)
    }

    pub fn voice_available(&self) -> bool {
        self.shared
            .status
            .lock()
            .is_ok_and(|status| status.voice_available)
    }

    pub fn reply(&self, id: u64, body: Value) {
        if let Ok(mut replies) = self.shared.replies.lock()
            && let Some(reply) = replies.remove(&id)
        {
            let _ = reply.send(body);
        }
    }

    #[cfg(feature = "lingosoul")]
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.runtime.enabled == enabled {
            return;
        }
        self.runtime.enabled = enabled;
        if enabled {
            self.reload();
        } else {
            self.stop();
        }
    }

    #[cfg(feature = "lingosoul")]
    pub fn reload(&mut self) {
        if !self.runtime.enabled {
            return;
        }
        let settings = match winisland_lingosoul::Settings::load(
            &crate::core::lingosoul_config::config_path(),
        ) {
            Ok(settings) => settings,
            Err(error) => {
                self.shared
                    .update_status(|status| status.error = Some(error));
                return;
            }
        };
        let client = match http_client(&settings.llm.proxy) {
            Ok(client) => client,
            Err(error) => {
                self.shared
                    .update_status(|status| status.error = Some(error));
                return;
            }
        };
        self.shared.update_status(|status| {
            status.enabled = true;
            status.error = None;
        });
        if let Some(assistant) = self
            .runtime
            .assistant
            .as_ref()
            .filter(|assistant| assistant.is_running())
        {
            if let Err(error) = assistant.configure(settings, client) {
                self.shared
                    .update_status(|status| status.error = Some(error));
            }
            return;
        }
        let generation = self
            .shared
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let host: winisland_lingosoul::SharedHost = Arc::new(Bridge {
            shared: Arc::clone(&self.shared),
            generation: Some(generation),
            computer_use: Mutex::new(ComputerUseSession::default()),
        });
        let assistant = winisland_lingosoul::Assistant::start(
            settings,
            crate::core::lingosoul_config::paths(),
            client,
            host,
        );
        if let Ok(mut input) = self.shared.input.lock() {
            *input = Some(assistant.input());
        }
        self.runtime.assistant = Some(assistant);
    }

    pub fn stop(&mut self) {
        #[cfg(feature = "lingosoul")]
        {
            self.shared.generation.fetch_add(1, Ordering::AcqRel);
            let active = self.runtime.assistant.is_some();
            self.runtime.assistant = None;
            if active {
                let models =
                    if winisland_lingosoul::models_ready(&crate::core::lingosoul_config::paths()) {
                        ModelState::Ready
                    } else {
                        ModelState::Missing
                    };
                self.shared.update_status(|status| {
                    status.models = models;
                });
            }
        }
        if let Ok(mut input) = self.shared.input.lock() {
            *input = None;
        }
        if let Ok(mut replies) = self.shared.replies.lock() {
            replies.clear();
        }
        if let Ok(mut requests) = self.shared.requests.lock() {
            requests.clear();
        }
        if let Ok(mut commands) = self.shared.commands.lock() {
            commands.clear();
        }
        if let Ok(mut progress) = self.shared.progress.lock() {
            *progress = None;
        }
        if let Ok(mut snapshot) = self.shared.snapshot.lock() {
            *snapshot = AssistantSnapshot::default();
        }
        self.shared.update_status(|status| {
            status.enabled = false;
            status.voice_available = false;
            status.error = None;
            status.voiceprint = VoiceprintStatus::default();
        });
    }

    pub fn shutdown(&mut self) {
        self.stop();
    }
}

impl Drop for AssistantLink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(feature = "lingosoul")]
fn http_client(proxy: &str) -> Result<reqwest::Client, String> {
    crate::utils::proxy::apply(reqwest::Client::builder(), proxy)
        .connect_timeout(std::time::Duration::from_secs(15))
        .user_agent("WinIsland-LingoSoul")
        .build()
        .map_err(|error| error.without_url().to_string())
}

#[cfg(feature = "lingosoul")]
struct Bridge {
    shared: Arc<Shared>,
    generation: Option<u64>,
    computer_use: Mutex<ComputerUseSession>,
}

#[cfg(feature = "lingosoul")]
#[derive(Default)]
struct ComputerUseSession {
    handles: HashMap<String, String>,
    allowed: HashSet<String>,
    denied: HashSet<String>,
}

#[cfg(feature = "lingosoul")]
impl Bridge {
    fn live(&self) -> bool {
        self.generation
            .is_none_or(|generation| generation == self.shared.generation.load(Ordering::Acquire))
    }

    fn computer_use_failed(&self, error: &str) {
        if (error.contains("CUA_BROKEN")
            || error.contains("CUA_PROTOCOL")
            || error.contains("CUA_TIMEOUT")
            || error.contains("CUA_BUSY")
            || error.contains("NATIVE_EXITED")
            || error.contains("NATIVE_IO"))
            && let Ok(mut session) = self.computer_use.lock()
        {
            session.handles.clear();
        }
    }
}

#[cfg(feature = "lingosoul")]
impl winisland_lingosoul::Host for Bridge {
    fn emit(&self, event: winisland_lingosoul::Event) {
        use winisland_lingosoul::Event;
        if !self.live() {
            return;
        }
        match event {
            Event::Snapshot(value) => {
                if let Ok(mut snapshot) = self.shared.snapshot.lock() {
                    *snapshot = value;
                }
                if self
                    .shared
                    .snapshot
                    .lock()
                    .is_ok_and(|snapshot| snapshot.state != AssistantState::Searching)
                    && let Ok(mut progress) = self.shared.progress.lock()
                {
                    *progress = None;
                }
            }
            Event::Command(command) => {
                if let Ok(mut commands) = self.shared.commands.lock() {
                    commands.push(command);
                }
            }
            Event::History(messages) => {
                if let Ok(mut chat) = self.shared.chat.lock() {
                    chat.messages = messages;
                    chat.revision = chat.revision.wrapping_add(1);
                }
            }
            Event::VoiceAvailable(available) => {
                self.shared.update_status(|status| {
                    status.voice_available = available;
                    if available {
                        status.error = None;
                    }
                });
            }
            Event::VoiceTranscript(text) => {
                if let Ok(mut transcripts) = self.shared.voice_transcripts.lock() {
                    transcripts.push(text);
                }
            }
            Event::Progress(progress) => {
                let accepted = if let Ok(mut snapshot) = self.shared.snapshot.lock() {
                    if matches!(
                        snapshot.state,
                        AssistantState::Thinking | AssistantState::Searching
                    ) {
                        snapshot.state = AssistantState::Searching;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if accepted && let Ok(mut current) = self.shared.progress.lock() {
                    *current = Some(progress);
                }
            }
            Event::Models(models) => {
                let ready = models == ModelState::Ready;
                self.shared.update_status(|status| {
                    if status.models != models {
                        match &models {
                            ModelState::Ready => {
                                log::info!("LingoSoul: bundled speech models are ready")
                            }
                            ModelState::Failed(error) => {
                                log::error!("LingoSoul speech models failed: {error}")
                            }
                            ModelState::Missing => {
                                log::warn!("LingoSoul: bundled speech models are missing")
                            }
                        }
                    }
                    status.models = models;
                    if ready {
                        status.error = None;
                    }
                });
            }
            Event::Voiceprint(voiceprint) => self.shared.update_status(|status| {
                status.voiceprint = voiceprint;
            }),
            Event::Error(error) => self
                .shared
                .update_status(|status| status.error = Some(error)),
            Event::Stopped => {
                if let Ok(mut input) = self.shared.input.lock() {
                    *input = None;
                }
                if let Ok(mut progress) = self.shared.progress.lock() {
                    *progress = None;
                }
                self.shared.update_status(|status| {
                    status.enabled = false;
                    status.voice_available = false;
                    status.voiceprint = VoiceprintStatus::default();
                });
            }
        }
        crate::platform::wake();
    }

    fn request(&self, body: Value) -> oneshot::Receiver<Value> {
        let (reply, receiver) = oneshot::channel();
        if !self.live() {
            return receiver;
        }
        let id = self.shared.next_request.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut replies) = self.shared.replies.lock() {
            replies.retain(|_, reply| !reply.is_closed());
            if replies.len() >= 128 {
                return receiver;
            }
            replies.insert(id, reply);
        } else {
            return receiver;
        }
        if let Ok(mut requests) = self.shared.requests.lock() {
            requests.push(AssistantRequest { id, body });
        }
        crate::platform::wake();
        receiver
    }

    fn language(&self) -> String {
        winisland_core::i18n::current_lang()
    }

    fn local_time(&self) -> String {
        let time = crate::platform::shell().local_datetime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.year, time.month, time.day, time.hour, time.minute, time.second
        )
    }

    fn open_app(&self, name: &str) -> Result<String, String> {
        crate::platform::shell()
            .launch_application(name)
            .map_err(|error| error.to_string())
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::platform::shell()
            .open_url(url)
            .map_err(|error| error.to_string())
    }

    fn media_control(&self, action: &str, percent: Option<u64>) -> Result<(), String> {
        use winisland_platform::MediaCommand;
        if matches!(action, "mute" | "volume_up" | "volume_down" | "set_volume") {
            let audio = crate::platform::audio();
            if action == "mute" {
                return audio.toggle_mute().map_err(|error| error.to_string());
            }
            let percent = if action == "set_volume" {
                percent.ok_or("set_volume requires percent")?
            } else {
                percent.unwrap_or(10)
            };
            if percent > 100 {
                return Err("Volume percent must be from 0 to 100".into());
            }
            let amount = percent as f32 / 100.0;
            let level = match action {
                "set_volume" => amount,
                "volume_up" => audio.volume().map_err(|error| error.to_string())?.level + amount,
                "volume_down" => audio.volume().map_err(|error| error.to_string())?.level - amount,
                _ => return Err("Unsupported volume operation".into()),
            };
            return audio
                .set_volume(level.clamp(0.0, 1.0))
                .map_err(|error| error.to_string());
        }
        let context = crate::platform::media()
            .open_context()
            .map_err(|error| error.to_string())?;
        let session = context.current().ok_or("No media session is available")?;
        let command = match action {
            "play_pause" => MediaCommand::Toggle,
            "next" => MediaCommand::Next,
            "previous" => MediaCommand::Previous,
            _ => return Err("Unsupported media operation".into()),
        };
        match session.send(command).map_err(|error| error.to_string())? {
            true => Ok(()),
            false => Err("The media session rejected the command".into()),
        }
    }

    fn media_status(&self) -> Result<Value, String> {
        let context = crate::platform::media()
            .open_context()
            .map_err(|error| error.to_string())?;
        let session = context
            .current()
            .or_else(|| context.sessions().into_iter().next())
            .ok_or("No media session is available")?;
        let track = session.track().map_err(|error| error.to_string())?;
        let timeline = session.timeline();
        let controls = session.controls();
        let duration = timeline
            .map(|timeline| timeline.duration.as_secs_f64())
            .filter(|duration| *duration > 0.0);
        Ok(serde_json::json!({
            "source": session.source_app_id(),
            "title": track.title,
            "artist": track.artist,
            "album": track.album,
            "playing": session.is_playing(),
            "position_seconds": timeline.map(|timeline| timeline.position.as_secs_f64()),
            "duration_seconds": duration,
            "seekable": controls.seek,
        }))
    }

    fn media_seek(&self, position_seconds: f64) -> Result<Value, String> {
        if !position_seconds.is_finite() || position_seconds < 0.0 {
            return Err("The seek position must be a non-negative number".into());
        }
        let context = crate::platform::media()
            .open_context()
            .map_err(|error| error.to_string())?;
        let session = context
            .current()
            .or_else(|| context.sessions().into_iter().next())
            .ok_or("No media session is available")?;
        if !session.controls().seek {
            return Err("The current media session does not support seeking".into());
        }
        let timeline = session.timeline();
        let duration = timeline
            .map(|timeline| timeline.duration.as_secs_f64())
            .filter(|duration| *duration > 0.0);
        let target = position_seconds.min(duration.unwrap_or(position_seconds));
        let accepted = session
            .send(winisland_platform::MediaCommand::Seek(
                std::time::Duration::from_secs_f64(target),
            ))
            .map_err(|error| error.to_string())?;
        if !accepted {
            return Err("The media session rejected the seek".into());
        }
        Ok(serde_json::json!({
            "position_seconds": target,
            "duration_seconds": duration,
            "accepted": true,
        }))
    }

    fn clipboard_read(&self, max_chars: usize) -> Result<String, String> {
        crate::platform::shell()
            .clipboard_text(max_chars)
            .ok_or_else(|| "The clipboard contains no text".into())
    }

    fn clipboard_write(&self, text: &str) -> Result<(), String> {
        crate::platform::shell()
            .set_clipboard_text(text)
            .map_err(|error| error.to_string())
    }

    fn decode_image(&self, path: &std::path::Path, max_side: u32) -> Result<Vec<u8>, String> {
        crate::platform::shell()
            .decode_image_jpeg(path, max_side)
            .map_err(|error| error.to_string())
    }

    fn computer_use(&self, method: &str, params: Value) -> Result<Value, String> {
        let mouse_operation = matches!(
            method,
            "click" | "mouseMove" | "toggleMouse" | "drag" | "scroll"
        );
        if method == "scroll"
            || (mouse_operation
                && params
                    .get("useSystemInput")
                    .and_then(Value::as_bool)
                    .is_some_and(|value| value))
        {
            return Err(
                "Real system mouse input is unavailable to the assistant. Use UI Automation element actions or background mouse input instead; system keyboard input remains available for keyboard actions."
                    .into(),
            );
        }
        if !matches!(
            method,
            "getCapabilities" | "listApps" | "findApps" | "getApp"
        ) {
            let handle = params
                .get("appHandle")
                .and_then(Value::as_str)
                .ok_or("Missing appHandle for this Computer Use operation")?;
            let approved = self
                .computer_use
                .lock()
                .map(|session| session.handles.contains_key(handle))
                .unwrap_or(false);
            if !approved {
                return Err(
                    "This application has not been approved in the current assistant session. Call getApp first so the user can approve it."
                        .into(),
                );
            }
        }
        if method == "getApp" {
            let result = match cua_request(method, params) {
                Ok(result) => result,
                Err(error) => {
                    self.computer_use_failed(&error);
                    return Err(error);
                }
            };
            let handle = result
                .get("appHandle")
                .and_then(Value::as_str)
                .ok_or("The Computer Use helper did not return an application handle")?
                .to_owned();
            let name = result
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("the selected application")
                .to_owned();
            let identity = result
                .get("authorization")
                .and_then(|authorization| authorization.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let stored_allowed = identity
                .as_ref()
                .is_some_and(|identity| crate::core::cua_permissions::is_allowed(identity));
            let (session_allowed, already_denied) = self
                .computer_use
                .lock()
                .map(|session| {
                    let allowed = identity
                        .as_ref()
                        .is_some_and(|identity| session.allowed.contains(identity));
                    let denied = identity
                        .as_ref()
                        .is_some_and(|identity| session.denied.contains(identity));
                    (allowed, denied)
                })
                .unwrap_or((false, false));
            let already_allowed = session_allowed || stored_allowed;
            if already_denied {
                return Err(format!(
                    "The user denied access to {name} in this assistant session"
                ));
            }
            if !already_allowed {
                let approved = crate::platform::shell().confirm_information(
                    &winisland_core::i18n::tr("cua_approval_title"),
                    &winisland_core::i18n::tr_args("cua_approval_body", &[&name]),
                );
                if !approved {
                    if let Ok(mut session) = self.computer_use.lock()
                        && let Some(identity) = identity
                    {
                        session.denied.insert(identity);
                    }
                    return Err(format!("The user denied access to {name}"));
                }
                let remember = identity.is_some()
                    && crate::platform::shell().confirm_information(
                        &winisland_core::i18n::tr("cua_approval_title"),
                        &winisland_core::i18n::tr_args("cua_remember_body", &[&name]),
                    );
                let mut session = self
                    .computer_use
                    .lock()
                    .map_err(|_| "Computer Use session state is unavailable")?;
                if let Some(identity) = &identity {
                    session.allowed.insert(identity.clone());
                }
                session.handles.insert(handle.clone(), name.clone());
                drop(session);
                if remember
                    && let Some(identity) = &identity
                    && let Err(error) = crate::core::cua_permissions::remember(identity, &name)
                {
                    log::warn!("Cannot remember Computer Use permission: {error}");
                    crate::platform::shell().information_dialog(
                        &winisland_core::i18n::tr("cua_approval_title"),
                        &winisland_core::i18n::tr_args("cua_remember_failed", &[&error]),
                    );
                }
            } else if let Ok(mut session) = self.computer_use.lock() {
                session.handles.insert(handle.clone(), name.clone());
            }
            let mut public = serde_json::Map::new();
            public.insert("appHandle".into(), Value::String(handle));
            public.insert("name".into(), Value::String(name));
            if let Some(running) = result.get("running") {
                public.insert("running".into(), running.clone());
            }
            return Ok(Value::Object(public));
        }
        let result = cua_request(method, params);
        if let Err(error) = &result {
            self.computer_use_failed(error);
        }
        result
    }

    fn set_computer_use_animations(&self, enabled: bool) {
        crate::platform::computer_use().set_animations_enabled(enabled);
    }

    fn computer_use_clear_animations(&self) {
        crate::platform::computer_use().clear_animations();
    }

    fn computer_use_activity_notice(&self) -> Option<String> {
        let approved = self
            .computer_use
            .lock()
            .map(|session| session.handles.keys().cloned().collect::<HashSet<_>>())
            .unwrap_or_default();
        if approved.is_empty() {
            return None;
        }
        let raw = match crate::platform::computer_use().take_window_activity() {
            Ok(raw) => raw,
            Err(error) => {
                if !approved.is_empty() {
                    log::warn!("Cannot read Computer Use window activity: {error}");
                }
                return None;
            }
        };
        let rows: Value = serde_json::from_str(&raw).ok()?;
        let mut external = Vec::new();
        let mut agent = Vec::new();
        for row in rows.as_array()? {
            let Some(handle) = row.get("appHandle").and_then(Value::as_str) else {
                continue;
            };
            if !approved.contains(handle) {
                continue;
            }
            let Some(window) = row.get("windowId").and_then(Value::as_str) else {
                continue;
            };
            match row.get("source").and_then(Value::as_str) {
                Some("external-input") => external.push(window.to_owned()),
                Some("agent") => agent.push(window.to_owned()),
                _ => {}
            }
        }
        external.sort_by_key(|window| window.parse::<u64>().unwrap_or(u64::MAX));
        external.dedup();
        agent.sort_by_key(|window| window.parse::<u64>().unwrap_or(u64::MAX));
        agent.dedup();
        if external.is_empty() && agent.is_empty() {
            return None;
        }
        Some(activity_notice(&external, &agent))
    }
}

#[cfg(feature = "lingosoul")]
fn activity_notice(external: &[String], agent: &[String]) -> String {
    fn listed(ids: &[String]) -> String {
        match ids {
            [] => String::new(),
            [one] => one.clone(),
            [one, two] => format!("{one} and {two}"),
            many => {
                let Some((last, rest)) = many.split_last() else {
                    return String::new();
                };
                format!("{}, and {last}", rest.join(", "))
            }
        }
    }
    let mut lines = Vec::new();
    for (ids, actor) in [
        (external, "A user or an automated program"),
        (agent, "Another agent"),
    ] {
        if ids.is_empty() {
            continue;
        }
        let noun = if ids.len() == 1 { "window" } else { "windows" };
        lines.push(format!("{actor} interacted with {noun} {}.", listed(ids)));
    }
    let body = if external.len() + agent.len() == 1 {
        format!(
            "{} Check its current state before acting on an earlier observation.",
            lines.first().map_or("", String::as_str)
        )
    } else {
        format!(
            "{}\nRecheck any listed window before relying on an earlier observation.",
            lines.join("\n")
        )
    };
    format!("<system-reminder>\n{body}\n</system-reminder>")
}

#[cfg(feature = "lingosoul")]
fn cua_request(method: &str, params: Value) -> Result<Value, String> {
    let params = serde_json::to_string(&params)
        .map_err(|error| format!("Cannot encode Computer Use parameters: {error}"))?;
    let result = crate::platform::computer_use().request(method, &params)?;
    serde_json::from_str(&result)
        .map_err(|error| format!("Computer Use returned invalid JSON: {error}"))
}

#[cfg(feature = "lingosoul")]
pub fn history_path() -> std::path::PathBuf {
    crate::core::lingosoul_config::paths().history()
}

#[cfg(feature = "lingosoul")]
pub fn clear_history_file() {
    let path = history_path();
    if path.exists()
        && let Err(error) = std::fs::write(path, "")
    {
        SHARED.update_status(|status| status.error = Some(error.to_string()));
        return;
    }
    if let Ok(mut chat) = SHARED.chat.lock() {
        chat.messages.clear();
        chat.revision = chat.revision.wrapping_add(1);
    }
    crate::platform::wake();
}
