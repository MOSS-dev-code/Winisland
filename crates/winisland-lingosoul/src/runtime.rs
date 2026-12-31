// Modified by MOSS-dev-code, 2026-12;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use tokio::task::{Id, JoinError, JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use winisland_core::assistant::{
    AssistantInput, AssistantMode, AssistantSnapshot, AssistantState, ChatAttachment,
    MAX_CHAT_ATTACHMENTS, ModelState, VoiceprintStatus,
};
use winisland_core::i18n::{tr, tr_args};

use crate::conversation::{CANCELLED_ERROR, Conversation, Rounds, Via, card_text, extract_round};
use crate::history::{History, Role};
use crate::memory::Memory;
use crate::voiceprint::VoiceProfile;
use crate::{Event, Paths, Settings, SharedHost, models, voice};

pub struct Assistant {
    input: mpsc::UnboundedSender<AssistantInput>,
    settings: watch::Sender<(Settings, reqwest::Client)>,
    stop: CancellationToken,
    worker: JoinHandle<()>,
}

impl Assistant {
    pub fn start(
        settings: Settings,
        paths: Paths,
        client: reqwest::Client,
        host: SharedHost,
    ) -> Self {
        let (input, receiver) = mpsc::unbounded_channel();
        let (settings, updates) = watch::channel((settings, client));
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let worker = tokio::spawn(async move {
            let (settings, client) = updates.borrow().clone();
            Session::new(settings, paths, client, Arc::clone(&host))
                .run(receiver, updates, cancelled)
                .await;
            host.emit(Event::Stopped);
        });
        Self {
            input,
            settings,
            stop,
            worker,
        }
    }

    pub fn input(&self) -> mpsc::UnboundedSender<AssistantInput> {
        self.input.clone()
    }

    pub fn configure(&self, settings: Settings, client: reqwest::Client) -> Result<(), String> {
        self.settings
            .send((settings, client))
            .map_err(|_| "The assistant is not running".into())
    }

    pub fn is_running(&self) -> bool {
        !self.worker.is_finished() && !self.input.is_closed()
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for Assistant {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct Answer {
    id: u64,
    via: Via,
    question: String,
    text: Result<String, String>,
}

/// The cancellation token and progress switch of one answer. The conversation itself lives in
/// the spawned task, so every answer runs independently of every other answer.
struct TaskControl {
    cancel: CancellationToken,
    announce: Arc<AtomicBool>,
    /// Tokio's task id, the only id a JoinError carries back to the session.
    runner: Id,
}

struct Session {
    settings: Settings,
    paths: Paths,
    client: reqwest::Client,
    host: SharedHost,
    history: History,
    memory: Arc<Memory>,
    voice: Option<voice::Voice>,
    voice_sender: mpsc::UnboundedSender<voice::Message>,
    voice_events: mpsc::UnboundedReceiver<voice::Message>,
    answers: JoinSet<Answer>,
    tasks: HashMap<u64, TaskControl>,
    active: Option<u64>,
    sequence: u64,
    mode: AssistantMode,
    mode_overridden: bool,
    panel_open: bool,
    voice_via: Via,
    follow_up: Option<String>,
    reply_until: Option<Instant>,
    voiceprint: Option<Arc<VoiceProfile>>,
    voice_enrolling: bool,
    voiceprint_progress: (u8, u8),
    voiceprint_message: Option<String>,
    rounds: Rounds,
    extractions: JoinSet<Result<usize, String>>,
}

impl Session {
    fn new(settings: Settings, paths: Paths, client: reqwest::Client, host: SharedHost) -> Self {
        let history = History::load(paths.history());
        host.emit(Event::History(history.snapshot()));
        let memory = Arc::new(Memory::load(paths.memory()));
        let mode = settings.assistant.default_mode;
        let (voice_sender, voice_events) = mpsc::unbounded_channel();
        let voiceprint = match VoiceProfile::load(&paths.voiceprint()) {
            Ok(profile) => profile.map(Arc::new),
            Err(error) => {
                log::warn!("LingoSoul voiceprint cannot be loaded: {error}");
                None
            }
        };
        let mut session = Self {
            settings,
            paths,
            client,
            host,
            history,
            memory,
            voice: None,
            voice_sender,
            voice_events,
            answers: JoinSet::new(),
            tasks: HashMap::new(),
            active: None,
            sequence: 0,
            mode,
            mode_overridden: false,
            panel_open: false,
            voice_via: Via::Voice,
            follow_up: None,
            reply_until: None,
            voiceprint,
            voice_enrolling: false,
            voiceprint_progress: (0, 0),
            voiceprint_message: None,
            rounds: Rounds::default(),
            extractions: JoinSet::new(),
        };
        session.emit_voiceprint();
        session.refresh_models();
        session.idle();
        session
    }

    async fn run(
        mut self,
        mut input: mpsc::UnboundedReceiver<AssistantInput>,
        mut updates: watch::Receiver<(Settings, reqwest::Client)>,
        stop: CancellationToken,
    ) {
        let mut clock = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                next = input.recv() => match next {
                    Some(command) => self.input(command).await,
                    None => break,
                },
                changed = updates.changed() => {
                    if changed.is_err() { break; }
                    let (settings, client) = updates.borrow_and_update().clone();
                    self.reconfigure(settings, client).await;
                },
                Some(event) = self.voice_events.recv() => self.voice_event(event),
                Some(answer) = self.answers.join_next(), if !self.answers.is_empty() => {
                    match answer {
                        Ok(answer) => self.finish_answer(answer),
                        Err(error) if error.is_cancelled() => {},
                        Err(error) => self.answer_failed(error),
                    }
                },
                Some(result) = self.extractions.join_next(), if !self.extractions.is_empty() => {
                    self.extraction_finished(result);
                },
                _ = clock.tick() => {
                    if self.reply_until.is_some_and(|until| Instant::now() >= until) {
                        self.reply_until = None;
                        self.idle();
                    }
                    if self.auto_extract_enabled() && self.rounds.due(Instant::now()) {
                        self.start_extraction();
                    }
                },
            }
        }
        input.close();
        self.cancel_tasks();
        self.reset_rounds().await;
        self.idle();
        if let Some(voice) = self.voice.take() {
            voice.shutdown().await;
        }
        self.host.emit(Event::VoiceAvailable(false));
        self.idle();
    }

    async fn reconfigure(&mut self, settings: Settings, client: reqwest::Client) {
        // Turning preservation off restores the old behaviour and stops every running task.
        // Saving settings while preservation is on must leave foreground and background tasks
        // running; they keep the settings and conversation they were started with.
        if !settings.assistant.preserve_running_tasks {
            self.cancel_tasks();
        }
        self.reset_rounds().await;
        let new_voiceprint = match VoiceProfile::load(&self.paths.voiceprint()) {
            Ok(profile) => profile.map(Arc::new),
            Err(error) => {
                log::warn!("LingoSoul voiceprint cannot be loaded: {error}");
                None
            }
        };
        let old_options = self.voice_options(&self.settings, self.voiceprint.clone());
        let new_options = self.voice_options(&settings, new_voiceprint.clone());
        let restart_voice = old_options != new_options;
        self.voiceprint = new_voiceprint;
        if restart_voice {
            if let Some(voice) = self.voice.take() {
                voice.shutdown().await;
            }
            while self.voice_events.try_recv().is_ok() {}
            self.host.emit(Event::VoiceAvailable(false));
            self.voice_enrolling = false;
            self.voiceprint_progress = (0, 0);
            self.voiceprint_message = None;
        } else if let Some(voice) = &self.voice {
            voice.stop_listening();
        }
        if !self.mode_overridden {
            self.mode = settings.assistant.default_mode;
        }
        self.settings = settings;
        self.client = client;
        self.emit_voiceprint();
        self.memory = Arc::new(Memory::load(self.paths.memory()));
        self.follow_up = None;
        self.reply_until = None;
        // Only an idle foreground may be reset; a running answer keeps its snapshot.
        if self.active.is_none() {
            self.idle();
        }
        self.refresh_models();
    }

    async fn input(&mut self, input: AssistantInput) {
        match input {
            AssistantInput::Ask { text, attachments }
                if !text.trim().is_empty() || !attachments.is_empty() =>
            {
                self.ask(text, attachments, Via::Text)
            }
            AssistantInput::Ask { .. } => {}
            AssistantInput::AskVoice { text, attachments }
                if !text.trim().is_empty() || !attachments.is_empty() =>
            {
                self.ask(text, attachments, Via::PanelVoice)
            }
            AssistantInput::AskVoice { .. } => {}
            AssistantInput::Listen => {
                self.interrupt_answer();
                if self.voice_enrolling {
                    self.voice_enrolling = false;
                    self.voiceprint_progress = (0, 0);
                    self.voiceprint_message = None;
                    self.emit_voiceprint();
                }
                self.follow_up = None;
                self.reply_until = None;
                self.voice_via = if self.panel_open {
                    Via::PanelVoice
                } else {
                    Via::Voice
                };
                if let Some(voice) = &self.voice {
                    voice.listen(Duration::from_secs(8));
                    self.snapshot(
                        AssistantState::Listening,
                        "",
                        voice::VoiceTone::default(),
                        true,
                    );
                } else {
                    let text = tr("lingosoul_models_required");
                    self.snapshot(
                        AssistantState::Replying,
                        &text,
                        voice::VoiceTone::default(),
                        false,
                    );
                    self.reply_until = Some(Instant::now() + Duration::from_secs(5));
                }
            }
            AssistantInput::Cancel => {
                self.cancel_tasks();
                if let Some(voice) = &self.voice {
                    if self.voice_enrolling {
                        voice.cancel_enrollment();
                    } else {
                        voice.stop_listening();
                    }
                }
                if self.voice_enrolling {
                    self.voice_enrolling = false;
                    self.voiceprint_progress = (0, 0);
                    self.voiceprint_message = None;
                    self.emit_voiceprint();
                }
                self.follow_up = None;
                self.reply_until = None;
                self.idle();
            }
            AssistantInput::Panel(open) => {
                self.panel_open = open;
                if open {
                    self.voice_via = Via::PanelVoice;
                }
                self.follow_up = None;
                self.reply_until = None;
                if open && self.active.is_none() {
                    self.idle();
                }
            }
            AssistantInput::SetMode(mode) => {
                if self.mode != mode {
                    self.interrupt_answer();
                    if let Some(voice) = &self.voice {
                        voice.stop_listening();
                    }
                    self.mode = mode;
                    self.mode_overridden = true;
                    self.follow_up = None;
                    self.reply_until = None;
                    self.idle();
                }
            }
            AssistantInput::Clear => {
                self.cancel_tasks();
                self.reset_rounds().await;
                if let Some(voice) = &self.voice {
                    voice.stop_listening();
                }
                self.follow_up = None;
                self.reply_until = None;
                if let Err(error) = self.history.clear() {
                    self.error(error);
                }
                self.host.emit(Event::History(self.history.snapshot()));
                self.idle();
            }
            AssistantInput::Retention(days) => {
                if let Err(error) = self.history.set_retention(days) {
                    self.error(error);
                }
                self.host.emit(Event::History(self.history.snapshot()));
            }
            AssistantInput::EnrollVoiceprint => {
                let Some(voice) = &self.voice else {
                    self.error(tr("lingosoul_models_required"));
                    return;
                };
                if self.voice_enrolling {
                    return;
                }
                self.voice_enrolling = true;
                self.voiceprint_progress = (0, 3);
                self.voiceprint_message = None;
                self.emit_voiceprint();
                voice.enroll(3);
            }
            AssistantInput::CancelVoiceprint => {
                if let Some(voice) = &self.voice {
                    voice.cancel_enrollment();
                }
                self.voice_enrolling = false;
                self.voiceprint_progress = (0, 0);
                self.voiceprint_message = None;
                self.emit_voiceprint();
            }
        }
    }

    fn ask(&mut self, text: String, attachments: Vec<ChatAttachment>, via: Via) {
        let attachments: Vec<ChatAttachment> =
            attachments.into_iter().take(MAX_CHAT_ATTACHMENTS).collect();
        // Every answer owns its Conversation and Tools so a preserved task keeps running
        // while a new question starts, and neither task waits on the other's turns or lock.
        // Build it before storing this question, because answer() adds the question itself.
        let announce = Arc::new(AtomicBool::new(true));
        let mut conversation = match Conversation::new(
            self.settings.clone(),
            self.paths.clone(),
            Arc::clone(&self.host),
            self.client.clone(),
            &self.history,
            Arc::clone(&self.memory),
            Arc::clone(&announce),
        ) {
            Ok(conversation) => conversation,
            Err(error) => {
                self.error(error);
                return;
            }
        };
        self.interrupt_answer();
        if let Some(voice) = &self.voice {
            voice.stop_listening();
        }
        self.follow_up = None;
        self.reply_until = None;
        let display = attachment_display_text(&text, &attachments);
        if self.auto_extract_enabled() {
            self.rounds.touch();
        }
        if let Err(error) = self.history.push(Role::User, display.clone(), via.name()) {
            self.error(error);
        }
        self.host.emit(Event::History(self.history.snapshot()));
        self.sequence = self.sequence.wrapping_add(1);
        let id = self.sequence;
        let cancel = CancellationToken::new();
        self.active = Some(id);
        let mode = self.mode;
        self.snapshot(
            AssistantState::Thinking,
            "",
            voice::VoiceTone::default(),
            false,
        );
        let task_cancel = cancel.clone();
        let handle = self.answers.spawn(async move {
            let text = conversation
                .answer(&text, &attachments, via, mode, &task_cancel)
                .await;
            Answer {
                id,
                via,
                question: display,
                text,
            }
        });
        self.tasks.insert(
            id,
            TaskControl {
                cancel,
                announce,
                runner: handle.id(),
            },
        );
    }

    /// A new user interaction takes over the foreground. Preservation moves the running answer
    /// into the background (its progress announcements stop); otherwise every task is cancelled.
    fn interrupt_answer(&mut self) {
        if !self.settings.assistant.preserve_running_tasks {
            self.cancel_tasks();
            return;
        }
        if let Some(id) = self.active.take()
            && let Some(task) = self.tasks.get(&id)
        {
            task.announce.store(false, Ordering::Relaxed);
        }
    }

    fn cancel_tasks(&mut self) {
        self.active = None;
        for (_, task) in self.tasks.drain() {
            task.cancel.cancel();
        }
        self.answers.abort_all();
    }

    fn auto_extract_enabled(&self) -> bool {
        self.settings.assistant.memory_enabled && self.settings.assistant.memory_auto_extract
    }

    fn start_extraction(&mut self) {
        if !self.auto_extract_enabled() || !self.extractions.is_empty() {
            return;
        }
        let Some(messages) = self.rounds.begin() else {
            return;
        };
        let client = self.client.clone();
        let llm = self.settings.llm.clone();
        let memory = Arc::clone(&self.memory);
        let count = messages.len();
        log::info!("LingoSoul round memory extraction started ({count} messages)");
        self.extractions
            .spawn(async move { extract_round(&client, &llm, &memory, &messages).await });
    }

    fn extraction_finished(
        &mut self,
        result: Result<Result<usize, String>, tokio::task::JoinError>,
    ) {
        if !self.rounds.is_extracting() {
            return;
        }
        match result {
            Ok(Ok(saved)) => {
                self.rounds.succeeded();
                log::info!("LingoSoul round memory extraction completed: {saved} entries saved");
                log::Log::flush(log::logger());
            }
            Ok(Err(error)) => self.extraction_failed(error),
            Err(error) if error.is_cancelled() => {
                self.extraction_failed("The extraction task was cancelled".into());
            }
            Err(error) => self.extraction_failed(error.to_string()),
        }
    }

    fn extraction_failed(&mut self, error: String) {
        let retrying = self.rounds.failed(Instant::now());
        log::warn!(
            "LingoSoul round memory extraction failed{}: {error}",
            if retrying { " (will retry)" } else { "" }
        );
        log::Log::flush(log::logger());
    }

    async fn reset_rounds(&mut self) {
        self.rounds.clear();
        self.extractions.abort_all();
        while let Some(result) = self.extractions.join_next().await {
            if let Err(error) = result
                && !error.is_cancelled()
            {
                log::warn!("LingoSoul round memory extraction did not stop cleanly: {error}");
            }
        }
    }

    fn finish_answer(&mut self, answer: Answer) {
        let Answer {
            id,
            via,
            question,
            text,
        } = answer;
        // A task without a control was stopped by Cancel, Clear or session exit; its late result
        // is stale. Preserved tasks keep their control until they finish, even in the background.
        if self.tasks.remove(&id).is_none() {
            return;
        }
        if self.active != Some(id) {
            self.finish_background_answer(via, text);
            return;
        }
        self.active = None;
        let (text, completed) = match text {
            Ok(text) => (text, true),
            Err(error) if error == CANCELLED_ERROR => {
                self.idle();
                return;
            }
            Err(error) => (tr_args("lingosoul_request_failed", &[&error]), false),
        };
        self.record_answer(via, &text);
        if completed && self.auto_extract_enabled() {
            self.rounds.complete(&question, &text);
        }
        if via == Via::Voice && !self.panel_open {
            let text = card_text(&text);
            self.snapshot(
                AssistantState::Replying,
                &text,
                voice::VoiceTone::default(),
                false,
            );
            let hold =
                Duration::from_secs_f32((3.5 + 0.12 * text.chars().count() as f32).min(12.0));
            if let Some(voice) = &self.voice {
                voice.listen(hold + Duration::from_secs(5));
                self.follow_up = Some(text);
            } else {
                self.reply_until = Some(Instant::now() + hold);
            }
        } else {
            self.idle();
        }
    }

    /// A preserved task finished while another answer owns the foreground. Its text still joins
    /// the shared history, but it must not touch the foreground snapshot or the memory rounds:
    /// this exchange can complete after a newer round is pending or already extracting, where
    /// `rounds.complete` would add it out of order and restart the round's idle timer.
    fn finish_background_answer(&mut self, via: Via, text: Result<String, String>) {
        let text = match text {
            Ok(text) => text,
            Err(error) if error == CANCELLED_ERROR => return,
            Err(error) => tr_args("lingosoul_request_failed", &[&error]),
        };
        self.record_answer(via, &text);
    }

    fn record_answer(&mut self, via: Via, text: &str) {
        if let Err(error) = self
            .history
            .push(Role::Assistant, text.to_owned(), via.name())
        {
            self.error(error);
        }
        self.host.emit(Event::History(self.history.snapshot()));
    }

    /// A task stopped without returning an Answer. Only the answer that owns the foreground may
    /// report the failure and reset to idle; a background failure is logged and dropped.
    fn answer_failed(&mut self, error: JoinError) {
        let Some(id) = self
            .tasks
            .iter()
            .find_map(|(id, task)| (task.runner == error.id()).then_some(*id))
        else {
            log::warn!("LingoSoul task stopped unexpectedly: {error}");
            return;
        };
        self.tasks.remove(&id);
        if self.active == Some(id) {
            self.active = None;
            self.error(error.to_string());
            self.idle();
        } else {
            log::warn!("LingoSoul background task stopped unexpectedly: {error}");
        }
    }

    fn voice_event(&mut self, message: voice::Message) {
        let Some(voice) = &self.voice else {
            return;
        };
        if message
            .generation
            .is_some_and(|generation| generation != voice.generation())
        {
            return;
        }
        if self.voice_enrolling
            && matches!(
                &message.event,
                voice::Event::Wake
                    | voice::Event::Level(_)
                    | voice::Event::Transcribing
                    | voice::Event::Text(_)
                    | voice::Event::Silence
            )
        {
            return;
        }
        match message.event {
            voice::Event::Ready => self.host.emit(Event::VoiceAvailable(true)),
            voice::Event::Reconnecting(error) => {
                self.host.emit(Event::VoiceAvailable(false));
                self.error(tr_args("lingosoul_microphone_reconnecting", &[&error]));
                self.follow_up = None;
                self.reply_until = None;
                if self.active.is_none() {
                    self.idle();
                }
            }
            voice::Event::Warning(warning) => {
                self.error(tr_args("lingosoul_wake_warning", &[&warning]))
            }
            voice::Event::Wake => {
                self.interrupt_answer();
                self.follow_up = None;
                self.reply_until = None;
                self.voice_via = if self.panel_open {
                    Via::PanelVoice
                } else {
                    Via::Voice
                };
                self.snapshot(
                    AssistantState::Listening,
                    "",
                    voice::VoiceTone::default(),
                    true,
                );
            }
            voice::Event::Level(tone) if self.active.is_none() => {
                if let Some(text) = &self.follow_up {
                    self.snapshot(AssistantState::Replying, text, tone, true);
                } else {
                    self.snapshot(AssistantState::Listening, "", tone, true);
                }
            }
            voice::Event::Transcribing => self.snapshot(
                AssistantState::Thinking,
                "",
                voice::VoiceTone::default(),
                false,
            ),
            voice::Event::Text(text) if !text.is_empty() => {
                if self.voice_via == Via::PanelVoice {
                    self.follow_up = None;
                    self.reply_until = Some(Instant::now() + Duration::from_secs(5));
                    self.host.emit(Event::VoiceTranscript(text));
                } else {
                    self.ask(text, Vec::new(), self.voice_via);
                }
            }
            voice::Event::Text(_) | voice::Event::Silence => {
                self.follow_up = None;
                if self.active.is_none() {
                    self.idle();
                }
            }
            voice::Event::Failed { error, model } => {
                self.voice = None;
                self.voice_enrolling = false;
                self.voiceprint_progress = (0, 0);
                self.voiceprint_message = None;
                self.emit_voiceprint();
                self.host.emit(Event::VoiceAvailable(false));
                self.follow_up = None;
                self.reply_until = None;
                if model {
                    self.host.emit(Event::Models(ModelState::Failed(error)));
                } else {
                    self.error(tr_args("lingosoul_microphone_failed", &[&error]));
                }
                if self.active.is_none() {
                    self.idle();
                }
            }
            voice::Event::VoiceprintProgress {
                accepted,
                total,
                message,
            } => {
                self.voice_enrolling = true;
                self.voiceprint_progress = (accepted, total);
                self.voiceprint_message = message.map(tr);
                self.emit_voiceprint();
            }
            voice::Event::VoiceprintComplete => {
                self.voice_enrolling = false;
                self.voiceprint_progress = (3, 3);
                self.voiceprint_message = None;
                match VoiceProfile::load(&self.paths.voiceprint()) {
                    Ok(profile) => self.voiceprint = profile.map(Arc::new),
                    Err(error) => self.error(tr_args("lingosoul_voiceprint_failed", &[&error])),
                }
                self.emit_voiceprint();
            }
            voice::Event::VoiceprintAdapted(samples) => {
                match VoiceProfile::load(&self.paths.voiceprint()) {
                    Ok(profile) => self.voiceprint = profile.map(Arc::new),
                    Err(error) => self.error(tr_args("lingosoul_voiceprint_failed", &[&error])),
                }
                self.voiceprint_message = Some(tr_args(
                    "lingosoul_voiceprint_adapted",
                    &[&samples.to_string()],
                ));
                self.emit_voiceprint();
            }
            voice::Event::VoiceprintFailed(error) => {
                self.voice_enrolling = false;
                self.voiceprint_progress = (0, 0);
                self.voiceprint_message = None;
                self.error(tr_args("lingosoul_voiceprint_failed", &[&error]));
                self.emit_voiceprint();
            }
            voice::Event::VoiceprintCancelled => {
                self.voice_enrolling = false;
                self.voiceprint_progress = (0, 0);
                self.voiceprint_message = None;
                self.emit_voiceprint();
            }
            voice::Event::VoiceRejected(score) => {
                if let Some(score) = score {
                    log::info!(
                        "LingoSoul ignored a voice request: voiceprint similarity {score:.2}"
                    );
                }
                self.follow_up = None;
                self.reply_until = None;
                let text = if let Some(score) = score {
                    tr_args(
                        "lingosoul_voiceprint_rejected_score",
                        &[
                            &format!("{score:.2}"),
                            &format!("{:.2}", self.settings.voiceprint.threshold),
                        ],
                    )
                } else {
                    tr("lingosoul_voiceprint_rejected_unclear")
                };
                self.voiceprint_message = Some(text.clone());
                self.emit_voiceprint();
                self.snapshot(
                    AssistantState::Replying,
                    &text,
                    voice::VoiceTone::default(),
                    false,
                );
                self.reply_until = Some(Instant::now() + Duration::from_secs(3));
            }
            voice::Event::Level(_) => {}
        }
    }

    fn refresh_models(&mut self) {
        if models::ready(&self.paths.models) {
            self.host.emit(Event::Models(ModelState::Ready));
            if self.voice.is_none() {
                while self.voice_events.try_recv().is_ok() {}
                match voice::Voice::start(
                    self.paths.models.clone(),
                    self.voice_options(&self.settings, self.voiceprint.clone()),
                    self.voice_sender.clone(),
                ) {
                    Ok(voice) => self.voice = Some(voice),
                    Err(error) => self.error(error),
                }
            }
        } else {
            self.host.emit(Event::Models(ModelState::Missing));
        }
    }

    fn voice_options(
        &self,
        settings: &Settings,
        profile: Option<Arc<VoiceProfile>>,
    ) -> voice::VoiceOptions {
        voice::VoiceOptions {
            wake_words: settings.assistant.wake_words.clone(),
            wake_sensitivity: settings.assistant.wake_sensitivity.min(100),
            enforce: settings.voiceprint.enabled && profile.is_some(),
            threshold: settings.voiceprint.threshold.clamp(0.2, 0.95),
            profile,
            profile_path: self.paths.voiceprint(),
        }
    }

    fn voiceprint_status(&self) -> VoiceprintStatus {
        VoiceprintStatus {
            enrolled: self.voiceprint.is_some(),
            recording: self.voice_enrolling,
            accepted: self.voiceprint_progress.0,
            total: self.voiceprint_progress.1,
            samples: self
                .voiceprint
                .as_ref()
                .map_or(0, |profile| profile.embeddings.len() as u8),
            message: self.voiceprint_message.clone(),
        }
    }

    fn emit_voiceprint(&self) {
        self.host.emit(Event::Voiceprint(self.voiceprint_status()));
    }

    fn idle(&self) {
        self.host.emit(Event::Snapshot(AssistantSnapshot {
            mode: self.mode,
            ..Default::default()
        }));
    }
    fn error(&self, error: String) {
        self.host.emit(Event::Error(error));
    }
    fn snapshot(&self, state: AssistantState, text: &str, tone: voice::VoiceTone, listening: bool) {
        self.host.emit(Event::Snapshot(AssistantSnapshot {
            state,
            mode: self.mode,
            text: Arc::from(text),
            level: tone.level,
            brightness: tone.brightness,
            pitch: tone.pitch,
            listening,
        }));
    }
}

/// The user-visible and stored text for a message: attachment names are listed, never contents.
fn attachment_display_text(text: &str, attachments: &[ChatAttachment]) -> String {
    if attachments.is_empty() {
        return text.to_owned();
    }
    let names = attachments
        .iter()
        .map(|attachment| attachment.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let summary = tr_args("lingosoul_chat_attachment_names", &[&names]);
    if text.trim().is_empty() {
        summary
    } else {
        format!("{text}\n{summary}")
    }
}
