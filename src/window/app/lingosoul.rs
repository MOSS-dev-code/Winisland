// Modified by MOSS-dev-code, 2026-12;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use winisland_core::config::AppConfig;
use winisland_core::context::ActivityContent;
use winisland_core::physics::Spring;
use winisland_platform::{
    InputState, MouseButton, MouseWheelDelta, PlatformEvent, TextInputAction, TouchPhase,
};
use winisland_plugin_api::COMMAND_ENABLED;
use winisland_render::{Point, Rect};

use super::App;
use crate::core::assistant::{
    AssistantCommand, AssistantLink, AssistantProgress, AssistantRequest, AssistantState,
};
use crate::platform::WindowRef;
use crate::plugin::inventory::InstalledPlugin;
use crate::ui::island::multitask::activities::AssistantActivity;
use crate::ui::island::{LingoSoulDotsExit, LingoSoulStyle};
use crate::ui::lingosoul_chat::{ChatHit, ChatPanel};
use crate::ui::typewriter::Typewriter;

const DROP_HEIGHT: f32 = 2.9;
const DROP_ASPECT: f32 = 1.29;
const DROP_RADIUS: f32 = 0.5;
const DROP_SWELL: f32 = 0.07;
const THINKING_WIDTH: f32 = 1.55;
/// The search-state capsule matches the copied-link prompt's target geometry.
const SEARCH_MIN_WIDTH: f32 = 320.0;
const SEARCH_MIN_HEIGHT: f32 = 62.0;
const GLASS_WAIT: Duration = Duration::from_millis(600);
const WAVE_FADE: f32 = 0.5;
const WAVE_INTRO: f32 = 0.65;
const WAVE_CLOSE: f32 = 0.16;
const WAVE_SPEED: f32 = -2.3;
const PANEL_HEIGHT: f32 = 2.1;
const PANEL_SCREEN_SHARE: f32 = 0.62;
/// Island springs for the panel. The drop's springs overshoot about 20%, which on a panel
/// several times the compact height reads as a jolt; these settle with a few percent.
const PANEL_OPEN_SPRING: (f32, f32) = (0.065, 0.71);
const PANEL_CLOSE_SPRING: (f32, f32) = (0.2, 0.48);
const PANEL_PULL_SPRING: (f32, f32) = (0.3, 0.5);
/// Share of the way to the panel size a downward drag can stretch the island before release.
const PULL_STRETCH: f32 = 0.3;
const PLUGIN_CALL_TIMEOUT: Duration = Duration::from_secs(25);
/// A second tap within this window counts as a double tap.
const DOUBLE_TAP: Duration = Duration::from_millis(320);
const HOLD_TO_TALK: Duration = Duration::from_millis(600);
/// Answer entrance: the dots finish orbiting, shrink away, and leave the reply
/// springs a short head start so the outer frame visibly transforms first.
const ANSWER_CONVERGE_SECONDS: f32 = 0.62;
const ANSWER_SHRINK_SECONDS: f32 = 0.24;
const ANSWER_REPLY_DELAY: f32 = 0.14;
/// Synthetic command id for the hotkey that opens the chat panel.
pub(super) const CHAT_COMMAND: u64 = u64::MAX;

enum ReplyPresentation {
    Compact(Typewriter),
    Dialog,
}

#[derive(Clone, Copy)]
enum AnswerIntroSource {
    Thinking,
    Searching,
}

impl AnswerIntroSource {
    fn from_state(state: AssistantState) -> Option<Self> {
        match state {
            AssistantState::Thinking => Some(Self::Thinking),
            AssistantState::Searching => Some(Self::Searching),
            _ => None,
        }
    }
}

/// The answer's entrance from an orbital indicator. It keeps the source capsule
/// alive while the dots converge and shrink, then hands the frame to its reply
/// springs before any reply text is allowed out.
struct AnswerIntro {
    source: AnswerIntroSource,
    elapsed: f32,
}

impl AnswerIntro {
    fn new(source: AnswerIntroSource) -> Self {
        Self {
            source,
            elapsed: 0.0,
        }
    }

    fn dots_done(&self) -> bool {
        self.elapsed >= ANSWER_CONVERGE_SECONDS + ANSWER_SHRINK_SECONDS
    }

    fn reply_allowed(&self) -> bool {
        self.elapsed >= ANSWER_CONVERGE_SECONDS + ANSWER_SHRINK_SECONDS + ANSWER_REPLY_DELAY
    }

    fn dots_exit(&self) -> LingoSoulDotsExit {
        LingoSoulDotsExit {
            search: matches!(self.source, AnswerIntroSource::Searching),
            converge: (self.elapsed / ANSWER_CONVERGE_SECONDS).clamp(0.0, 1.0),
            shrink: ((self.elapsed - ANSWER_CONVERGE_SECONDS) / ANSWER_SHRINK_SECONDS)
                .clamp(0.0, 1.0),
        }
    }
}

pub(super) struct LingoSoulView {
    link: AssistantLink,
    /// The assistant's own state; `requested` is what the island shows of it.
    raw: AssistantState,
    expanded: bool,
    /// A reply that arrived while the island was expanded, shown once it collapses.
    deferred_reply: Option<Arc<str>>,
    deferred_until: Option<Instant>,
    pending_tap: Option<Instant>,
    connected: bool,
    retention_sent: Option<String>,
    requested: AssistantState,
    state: AssistantState,
    glass_ready: bool,
    warm_frames: u8,
    waiting_since: Option<Instant>,
    level: f32,
    brightness: f32,
    pitch: f32,
    drop: Spring,
    dots_alpha: Spring,
    search: Spring,
    cover: Spring,
    darken: Spring,
    reply: Spring,
    beam: Spring,
    panel: Spring,
    panel_open: bool,
    reply_intro: Option<AnswerIntro>,
    /// How far the compact island is being dragged down towards the panel, in pixels.
    pull: f32,
    /// `is_active` as of the last `activity_changed`.
    was_active: bool,
    chat: ChatPanel,
    window_extended: bool,
    screen_h: f32,
    plugin_calls: Vec<(u64, u64, Instant)>,
    hold: Option<(Instant, Point)>,
    hold_fired: bool,
    parked: Option<Instant>,
    status_revision: Option<u64>,
    reply_text: Arc<str>,
    reply_generation: u64,
    presented_reply: u64,
    reply_presentation: Option<ReplyPresentation>,
    pending_panel_reply: Option<usize>,
    wave_fade: f32,
    wave_intro: f32,
    wave_time: f32,
    phase: f32,
    dots: f32,
    unit: f32,
    progress: Option<AssistantProgress>,
}

fn is_drop(state: AssistantState) -> bool {
    matches!(state, AssistantState::Listening | AssistantState::Speaking)
}

/// Exponential approach in frame-rate units; `attack` is used while rising and
/// `release` while falling.
fn follow(current: f32, target: f32, attack: f32, release: f32, dt: f32) -> f32 {
    let rate = if target > current { attack } else { release };
    current + (target - current) * (1.0 - (1.0 - rate).powf(dt))
}

impl LingoSoulView {
    pub(super) fn new() -> Self {
        Self {
            link: AssistantLink::start(),
            raw: AssistantState::Idle,
            expanded: false,
            deferred_reply: None,
            deferred_until: None,
            pending_tap: None,
            connected: false,
            retention_sent: None,
            requested: AssistantState::Idle,
            state: AssistantState::Idle,
            glass_ready: false,
            warm_frames: 0,
            waiting_since: None,
            level: 0.0,
            brightness: 0.0,
            pitch: 0.0,
            drop: Spring::new(0.0),
            dots_alpha: Spring::new(0.0),
            search: Spring::new(0.0),
            cover: Spring::new(0.0),
            darken: Spring::new(1.0),
            reply: Spring::new(0.0),
            beam: Spring::new(0.0),
            panel: Spring::new(0.0),
            panel_open: false,
            reply_intro: None,
            pull: 0.0,
            was_active: false,
            chat: ChatPanel::default(),
            window_extended: false,
            screen_h: 0.0,
            plugin_calls: Vec::new(),
            hold: None,
            hold_fired: false,
            parked: None,
            status_revision: None,
            reply_text: Arc::from(""),
            reply_generation: 0,
            presented_reply: 0,
            reply_presentation: None,
            pending_panel_reply: None,
            wave_fade: 0.0,
            wave_intro: 0.0,
            wave_time: 0.0,
            phase: 0.0,
            dots: 0.0,
            unit: 0.0,
            progress: None,
        }
    }

    pub(super) fn wants_glass(&self) -> bool {
        self.requested != AssistantState::Idle
            || self.state != AssistantState::Idle
            || self.drop.value > 0.001
            || self.panel_open
            || self.panel.value > 0.001
    }

    pub(super) fn set_glass_ready(&mut self, ready: bool) {
        if !self.wants_glass() {
            self.glass_ready = false;
            self.warm_frames = 0;
        } else if ready || self.glass_ready {
            self.glass_ready = true;
            self.warm_frames = self.warm_frames.saturating_add(1);
        }
    }

    fn is_warm(&self) -> bool {
        self.warm_frames >= 2
    }

    pub(super) fn set_screen_height(&mut self, height: f32) {
        self.screen_h = height;
    }

    pub(super) fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    fn open_panel(&mut self) {
        self.parked = None;
        self.panel_open = true;
        self.chat.mode_menu_open = false;
        self.chat.scroll_to_end();
        self.link.set_panel_open(true);
    }

    fn close_panel(&mut self) {
        self.parked = matches!(
            self.raw,
            AssistantState::Listening
                | AssistantState::Thinking
                | AssistantState::Searching
                | AssistantState::Speaking
        )
        .then(Instant::now);
        self.panel_open = false;
        self.chat.focused = false;
        self.chat.mode_menu_open = false;
        self.chat.cancel_typing();
        self.link.set_panel_open(false);
    }

    /// What the compact island shows: nothing while expanded or while the panel hosts the
    /// exchange, and a held-back reply once the island collapses.
    fn visible_state(&mut self, raw: AssistantState, text: &Arc<str>) -> AssistantState {
        if self.parked.is_some() {
            return AssistantState::Idle;
        }
        if raw == AssistantState::Replying && self.expanded && !text.is_empty() {
            self.deferred_reply = Some(text.clone());
            self.deferred_until = None;
        } else if !matches!(raw, AssistantState::Idle | AssistantState::Replying) {
            self.deferred_reply = None;
        }
        if self.expanded {
            return AssistantState::Idle;
        }
        if raw == AssistantState::Idle
            && let Some(reply) = self.deferred_reply.clone()
        {
            let until = *self
                .deferred_until
                .get_or_insert_with(|| Instant::now() + reply_hold(&reply));
            if Instant::now() < until {
                self.reply_text = reply;
                return AssistantState::Replying;
            }
            self.deferred_reply = None;
            self.deferred_until = None;
        }
        if self.panel_open && raw != AssistantState::Replying {
            return AssistantState::Idle;
        }
        raw
    }

    pub(super) fn update(&mut self, dt: f32, config: &AppConfig) -> Option<u64> {
        let seconds = dt / 60.0;
        let mut timer = None;
        for command in self.link.take_commands() {
            match command {
                AssistantCommand::Timer(seconds) => {
                    log::info!("LingoSoul: timer {seconds}s");
                    timer = Some(seconds);
                }
                AssistantCommand::OpenChat => self.open_panel(),
            }
        }
        let mut snapshot = self.link.snapshot();
        let progress = self.link.progress();
        if snapshot.state == AssistantState::Thinking && progress.is_some() {
            snapshot.state = AssistantState::Searching;
        }
        let searching_intro = self
            .reply_intro
            .as_ref()
            .is_some_and(|intro| matches!(intro.source, AnswerIntroSource::Searching));
        if progress.is_some() {
            self.progress = progress;
        } else if self.search.value <= 0.001 && !searching_intro {
            // Keep the last live stage while the search capsule fades into the reply bubble.
            self.progress = None;
        }
        let previous_raw = self.raw;
        if snapshot.state == AssistantState::Listening && self.raw != AssistantState::Listening {
            self.parked = None;
        }
        self.raw = snapshot.state;
        if snapshot.state == AssistantState::Replying && !snapshot.text.is_empty() {
            if previous_raw != AssistantState::Replying
                || self.reply_text.as_ref() != snapshot.text.as_ref()
            {
                self.reply_generation = self.reply_generation.wrapping_add(1);
            }
            self.reply_text = snapshot.text.clone();
        }
        self.requested = self.visible_state(snapshot.state, &snapshot.text);
        if self.reply_presentation.is_some() && self.presented_reply != self.reply_generation {
            self.reply_presentation = None;
        }
        let link = &self.link;
        if let Some(index) = self.chat.sync(link.chat_revision(), || link.chat()) {
            self.pending_panel_reply = Some(index);
        }
        self.chat.connected = link.is_connected();
        self.chat.voice = link.voice_available();
        self.chat.mode = snapshot.mode;
        self.chat.thinking = self.panel_open
            && matches!(
                self.raw,
                AssistantState::Thinking | AssistantState::Searching
            );
        self.chat.listening = self.panel_open && is_drop(self.raw);
        self.chat.level = if self.chat.listening {
            snapshot.level
        } else {
            0.0
        };
        let previous_state = self.state;
        let blocked = is_drop(self.requested) && !is_drop(self.state) && !self.is_warm();
        if blocked {
            let since = *self.waiting_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= GLASS_WAIT {
                self.state = self.requested;
            }
        } else {
            self.waiting_since = None;
            self.state = self.requested;
        }
        if self.panel_open {
            if let Some(index) = self.pending_panel_reply.take() {
                let (w, h) = self.panel_size(config);
                self.chat.prepare(w, h, config.expanded_scale);
                self.chat.start_typing(index);
            }
        } else if self.state == AssistantState::Replying
            && !self.reply_text.is_empty()
            && self.reply_presentation.is_none()
        {
            let scale = config.expanded_scale;
            let (w, dialog_h) = self.panel_size(config);
            let layout = crate::ui::island::lingosoul_reply_layout(&self.reply_text, w, scale);
            if layout.height <= dialog_h {
                let total = layout.lines.iter().map(|line| line.chars().count()).sum();
                self.reply_presentation = Some(ReplyPresentation::Compact(Typewriter::new(total)));
                self.presented_reply = self.reply_generation;
                self.pending_panel_reply = None;
                if let Some(source) = AnswerIntroSource::from_state(previous_state) {
                    self.reply_intro = Some(AnswerIntro::new(source));
                    self.reply.value = 0.0;
                    self.reply.velocity = 0.0;
                }
            } else {
                self.reply_presentation = Some(ReplyPresentation::Dialog);
                self.presented_reply = self.reply_generation;
                self.open_panel();
                if let Some(index) = self.pending_panel_reply.take() {
                    self.chat.prepare(w, dialog_h, scale);
                    self.chat.start_typing(index);
                }
            }
        }
        // A long reply keeps the dialog presentation for this answer. If the user closes it,
        // there is no second compact copy and no reopening loop while the agent holds the reply.
        if matches!(self.reply_presentation, Some(ReplyPresentation::Dialog)) && !self.panel_open {
            self.state = AssistantState::Idle;
            self.requested = AssistantState::Idle;
        }
        if !matches!(self.state, AssistantState::Replying)
            || self.panel_open
            || !matches!(self.reply_presentation, Some(ReplyPresentation::Compact(_)))
        {
            self.reply_intro = None;
        }
        if let Some(intro) = &mut self.reply_intro {
            intro.elapsed += seconds;
        }

        let beam = self.state == AssistantState::Replying && snapshot.listening && !self.panel_open;
        self.beam
            .update_dt(if beam { 1.0 } else { 0.0 }, 0.12, 0.55, dt);
        self.beam.settle(if beam { 1.0 } else { 0.0 }, 0.001, 0.001);
        // Snapshot features arrive about every 30 ms. Keep the attack/release
        // soft so the ribbon glides between syllables like the reference orb
        // instead of snapping with every audio frame.
        let voiced = is_drop(self.state) || beam;
        self.level = follow(
            self.level,
            if voiced { snapshot.level } else { 0.0 },
            0.32,
            0.2,
            dt,
        );
        self.brightness = follow(
            self.brightness,
            if voiced { snapshot.brightness } else { 0.0 },
            0.28,
            0.18,
            dt,
        );
        self.pitch = follow(
            self.pitch,
            if voiced { snapshot.pitch } else { 0.0 },
            0.28,
            0.18,
            dt,
        );

        let drop = if is_drop(self.state) { 1.0 } else { 0.0 };
        self.drop.update_dt(drop, 0.16, 0.7, dt);
        self.drop.settle(drop, 0.001, 0.001);
        let thinking = self.state == AssistantState::Thinking && !self.panel_open;
        let thinking_exit = self.reply_intro.as_ref().is_some_and(|intro| {
            matches!(intro.source, AnswerIntroSource::Thinking) && !intro.dots_done()
        });
        let (dots, stiffness) = if thinking {
            (1.0, 0.06)
        } else if thinking_exit {
            (1.0, 0.3)
        } else {
            (0.0, 0.3)
        };
        self.dots_alpha.update_dt(dots, stiffness, 0.5, dt);
        self.dots_alpha.settle(dots, 0.001, 0.001);
        let searching = self.state == AssistantState::Searching && !self.panel_open;
        self.search.update_dt(
            if searching { 1.0 } else { 0.0 },
            if searching { 0.08 } else { 0.25 },
            0.62,
            dt,
        );
        self.search
            .settle(if searching { 1.0 } else { 0.0 }, 0.001, 0.001);
        let cover = if self.state == AssistantState::Idle && !self.panel_open {
            0.0
        } else {
            1.0
        };
        self.cover.update_dt(cover, 0.2, 0.5, dt);
        self.cover.settle(cover, 0.001, 0.001);
        let darken = if is_drop(self.state) { 0.0 } else { 1.0 };
        self.darken.update_dt(darken, 0.6, 0.4, dt);
        self.darken.settle(darken, 0.001, 0.001);
        let compact_reply = matches!(self.reply_presentation, Some(ReplyPresentation::Compact(_)));
        let reply_waiting = self
            .reply_intro
            .as_ref()
            .is_some_and(|intro| !intro.reply_allowed());
        let reply = if compact_reply
            && self.state == AssistantState::Replying
            && !self.panel_open
            && !reply_waiting
        {
            1.0
        } else {
            0.0
        };
        let reply_stiffness = if reply > 0.0 { 0.035 } else { 0.25 };
        self.reply.update_dt(reply, reply_stiffness, 0.55, dt);
        self.reply.settle(reply, 0.001, 0.001);
        let panel = if self.panel_open { 1.0 } else { 0.0 };
        let (panel_stiffness, panel_damping) = if self.panel_open {
            PANEL_OPEN_SPRING
        } else {
            // Slow enough that the island is home before `panel_motion` hands it back to the
            // bouncier compact spring, which would otherwise dip it below the compact size.
            (0.1, 0.6)
        };
        self.panel
            .update_dt(panel, panel_stiffness, panel_damping, dt);
        self.panel.settle(panel, 0.001, 0.001);
        if self
            .reply_intro
            .as_ref()
            .is_some_and(|intro| intro.reply_allowed() && self.dots_alpha.value.abs() <= 0.001)
        {
            self.reply_intro = None;
        }

        if let Some(ReplyPresentation::Compact(typing)) = &mut self.reply_presentation
            && compact_reply
            && self.state == AssistantState::Replying
            && !self.panel_open
            && self.reply.value >= 0.6
        {
            typing.advance(seconds);
        }
        if self.panel_open && self.panel.value >= 0.55 {
            self.chat.advance_typing(seconds);
        }
        if is_drop(self.state) {
            if self.drop.value > 0.99 {
                self.wave_fade = (self.wave_fade + seconds).min(WAVE_FADE);
                // Keep the drift close to the reference orb. Voice only nudges the
                // tempo; a loud syllable must not accelerate the whole ribbon.
                let tempo = 0.55 + 0.7 * self.level + 0.25 * self.pitch + 0.2 * self.brightness;
                self.wave_time += seconds * WAVE_SPEED * tempo;
                if self.wave_fade >= WAVE_FADE {
                    self.wave_intro = (self.wave_intro + seconds).min(WAVE_INTRO);
                }
            }
        } else {
            self.wave_fade = (self.wave_fade - seconds * WAVE_FADE / WAVE_CLOSE).max(0.0);
            self.wave_intro = 0.0;
            self.wave_time = 0.0;
        }

        if self.is_animating() {
            self.phase += dt / 60.0 * (1.0 + 2.0 * self.level);
            if self.reply_intro.as_ref().is_none_or(AnswerIntro::dots_done) {
                self.dots += dt / 60.0;
            }
        }
        timer
    }

    /// Whether the island is showing an exchange: the drop, dots, a reply or the panel.
    pub(super) fn is_active(&self) -> bool {
        self.requested != AssistantState::Idle || self.panel_open
    }

    /// Whether the compact wave, reply and chat visuals have completely faded back into the pill.
    pub(super) fn is_visually_idle(&self) -> bool {
        !self.is_active()
            && !self.wants_glass()
            && self.reply.value <= 0.001
            && self.dots_alpha.value <= 0.001
            && self.search.value <= 0.001
            && self.reply_intro.is_none()
            && self.beam.value <= 0.001
            && self.cover.value <= 0.001
            && self.wave_fade <= 0.0
    }

    /// The new `is_active` when an exchange has just started or ended.
    fn activity_changed(&mut self) -> Option<bool> {
        let active = self.is_active();
        (std::mem::replace(&mut self.was_active, active) != active).then_some(active)
    }

    pub(super) fn needs_backdrop(&self) -> bool {
        is_drop(self.requested) || is_drop(self.state) || self.drop.value > 0.001
    }

    pub(super) fn is_animating(&self) -> bool {
        let moving = |spring: &Spring| spring.velocity.abs() > 0.001;
        self.hold.is_some()
            || self.needs_backdrop()
            || self.requested != self.state
            || self.reply_intro.is_some()
            || self.dots_alpha.value > 0.001
            || self.search.value > 0.001
            || self.beam.value > 0.001
            || self.wave_fade > 0.0
            || self.chat.thinking
            || self.chat.listening
            || (self.panel_open && self.chat.is_typing())
            || matches!(
                self.reply_presentation.as_ref(),
                Some(ReplyPresentation::Compact(typing)) if !typing.is_finished()
            )
            || self.pending_tap.is_some()
            || moving(&self.drop)
            || moving(&self.cover)
            || moving(&self.reply)
            || moving(&self.darken)
            || moving(&self.dots_alpha)
            || moving(&self.search)
            || moving(&self.beam)
            || moving(&self.panel)
    }

    /// Plugin tool calls from the agent still waiting for the plugin's answer.
    pub(super) fn has_pending_requests(&self) -> bool {
        !self.plugin_calls.is_empty()
    }

    fn panel_size(&self, config: &AppConfig) -> (f32, f32) {
        let scale = config.expanded_scale;
        let mut h = config.expanded_height * PANEL_HEIGHT * scale;
        if self.screen_h > 0.0 {
            h = h.min(self.screen_h * PANEL_SCREEN_SHARE);
        }
        (
            config.expanded_width * scale,
            h.max(config.expanded_height * scale),
        )
    }

    /// Extra window height the open chat panel needs.
    pub(super) fn panel_extent(&self, config: &AppConfig) -> Option<f32> {
        (self.panel_open || self.panel.value > 0.001 || self.pull > 0.0)
            .then(|| self.panel_size(config).1)
    }

    pub(super) fn is_connected(&self) -> bool {
        self.link.is_connected()
    }

    pub(super) fn set_pull(&mut self, pull: f32) {
        self.pull = pull.max(0.0);
    }

    /// Spring stiffness and damping for the island while the panel is pulled, opens or closes.
    pub(super) fn panel_motion(&self) -> Option<(f32, f32)> {
        if self.panel_open {
            Some(PANEL_OPEN_SPRING)
        } else if self.pull > 0.0 {
            Some(PANEL_PULL_SPRING)
        } else if self.panel.value > 0.001 {
            Some(PANEL_CLOSE_SPRING)
        } else {
            None
        }
    }

    /// Stretches the compact island towards the panel while it is dragged down, with
    /// resistance, so the open that follows the release continues the same motion.
    pub(super) fn stretch(&self, config: &AppConfig, compact: (f32, f32, f32)) -> (f32, f32, f32) {
        if self.pull <= 0.0 || self.panel_open {
            return compact;
        }
        let (w, h, r) = compact;
        let (panel_w, panel_h) = self.panel_size(config);
        let span = (panel_h - h).max(1.0);
        let limit = span * PULL_STRETCH;
        let t = limit * (1.0 - (-self.pull / limit).exp()) / span;
        let panel_r = crate::ui::lingosoul_chat::PANEL_RADIUS * config.expanded_scale;
        (
            w + (panel_w.max(w) - w) * t,
            h + span * t,
            r + (panel_r.min(panel_h * 0.36) - r) * t,
        )
    }

    pub(super) fn target_size(
        &mut self,
        config: &AppConfig,
        compact_h: f32,
    ) -> Option<(f32, f32, f32)> {
        self.unit = compact_h;
        if self.panel_open {
            let (w, h) = self.panel_size(config);
            self.chat.prepare(w, h, config.expanded_scale);
            let radius = crate::ui::lingosoul_chat::PANEL_RADIUS * config.expanded_scale;
            return Some((w, h, radius.min(h * 0.36)));
        }
        if let Some(source) = self
            .reply_intro
            .as_ref()
            .filter(|intro| !intro.dots_done())
            .map(|intro| intro.source)
        {
            return Some(match source {
                AnswerIntroSource::Thinking => thinking_size(config, compact_h),
                AnswerIntroSource::Searching => search_size(config),
            });
        }
        match self.state {
            AssistantState::Idle => None,
            AssistantState::Thinking => Some(thinking_size(config, compact_h)),
            AssistantState::Searching => Some(search_size(config)),
            AssistantState::Replying => Some(reply_size(&self.reply_text, config, compact_h)),
            AssistantState::Listening | AssistantState::Speaking => {
                let h = compact_h * (DROP_HEIGHT + DROP_SWELL * self.level);
                Some((h * DROP_ASPECT, h, h * DROP_RADIUS))
            }
        }
    }

    pub(super) fn capture_extent(&self, config: &AppConfig) -> (f32, f32) {
        let unit = self.unit.max(1.0);
        let drop_h = unit * (DROP_HEIGHT + DROP_SWELL);
        let (card_w, card_h, _) = reply_size(&self.reply_text, config, unit);
        let panel_h = self.panel_extent(config).unwrap_or(0.0);
        let (search_w, search_h, _) = search_size(config);
        (
            (drop_h * DROP_ASPECT).max(card_w).max(search_w),
            drop_h.max(card_h).max(panel_h).max(search_h),
        )
    }

    pub(super) fn reply_text(&self) -> &str {
        &self.reply_text
    }

    pub(super) fn progress(&self) -> Option<&AssistantProgress> {
        self.progress.as_ref()
    }

    pub(super) fn chat(&self) -> &ChatPanel {
        &self.chat
    }

    pub(super) fn resume_activity(&self, now: Instant) -> Option<AssistantActivity> {
        self.parked
            .filter(|_| {
                !self.panel_open
                    && self.link.is_connected()
                    && (self.link.has_messages() || self.raw != AssistantState::Idle)
            })
            .map(|since| match self.raw {
                AssistantState::Listening
                | AssistantState::Thinking
                | AssistantState::Searching
                | AssistantState::Speaking => AssistantActivity::Working(
                    now.saturating_duration_since(since)
                        .as_secs_f32()
                        .rem_euclid(1.0)
                        * 360.0,
                ),
                AssistantState::Idle | AssistantState::Replying => AssistantActivity::Available,
            })
    }

    pub(super) fn style(&self) -> LingoSoulStyle {
        LingoSoulStyle {
            drop: self.drop.value.clamp(0.0, 1.0),
            level: self.level,
            brightness: self.brightness.clamp(0.0, 1.0),
            pitch: self.pitch.clamp(0.0, 1.0),
            phase: self.phase,
            dots: self.dots,
            dots_alpha: self.dots_alpha.value.clamp(0.0, 1.0),
            dots_exit: self.reply_intro.as_ref().map(AnswerIntro::dots_exit),
            search: self.search.value.clamp(0.0, 1.0),
            cover: self.cover.value.clamp(0.0, 1.0),
            unit: self.unit,
            darken: self.darken.value.clamp(0.0, 1.0),
            warmup: self.glass_ready && !self.is_warm(),
            reply: self.reply.value.clamp(0.0, 1.0),
            beam: self.beam.value.clamp(0.0, 1.0),
            panel: self.panel.value.clamp(0.0, 1.0),
            wave_fade: smooth_ease(self.wave_fade / WAVE_FADE),
            wave_intro: self.wave_intro / WAVE_INTRO,
            wave_time: self.wave_time,
            reply_typing: match self.reply_presentation.as_ref() {
                Some(ReplyPresentation::Compact(typing)) => Some(*typing),
                _ => None,
            },
        }
    }
}

impl App {
    pub(super) fn shutdown_assistant(&mut self) {
        self.lingosoul.link.shutdown();
        if let Some(host) = &self.plugin_host {
            for (_, sequence, _) in self.lingosoul.plugin_calls.drain(..) {
                host.runtime().extensions.cancel_assistant(sequence);
            }
        }
        self.lingosoul.parked = None;
        self.lingosoul.hold = None;
    }

    /// Answers assistant requests on the thread that owns the plugin host.
    pub(super) fn serve_assistant_requests(&mut self) {
        for AssistantRequest { id, body } in self.lingosoul.link.take_requests() {
            if !self.lingosoul.link.request_pending(id) {
                continue;
            }
            match body["request"].as_str() {
                Some("plugins") => {
                    let snapshot = self.plugin_snapshot(self.plugin_mgr.installed_plugins());
                    self.lingosoul.link.reply(id, snapshot);
                }
                Some("plugin_command") => {
                    let command = body["command"].as_str().unwrap_or_default();
                    let result = self
                        .plugin_host
                        .as_ref()
                        .map(|host| host.runtime().extensions.invoke(command, &[]));
                    let reply = match result {
                        Some(Ok(())) => json!({"ok": true, "text": "Command executed"}),
                        Some(Err(_)) => {
                            json!({"ok": false, "text": format!("Command {command} is unavailable")})
                        }
                        None => json!({"ok": false, "text": "The plugin system is unavailable"}),
                    };
                    self.lingosoul.link.reply(id, reply);
                }
                Some("plugin_call") => {
                    let tool = body["tool"].as_str().unwrap_or_default();
                    let args = body
                        .get("args")
                        .map_or_else(|| "{}".to_owned(), Value::to_string);
                    match self
                        .plugin_host
                        .as_ref()
                        .map(|host| host.runtime().extensions.call_assistant(tool, &args))
                    {
                        Some(Ok(sequence)) => self.lingosoul.plugin_calls.push((
                            id,
                            sequence,
                            Instant::now() + PLUGIN_CALL_TIMEOUT,
                        )),
                        _ => self.lingosoul.link.reply(
                            id,
                            json!({"ok": false, "text": format!("Plugin tool {tool} is unavailable")}),
                        ),
                    }
                }
                _ => self
                    .lingosoul
                    .link
                    .reply(id, json!({"ok": false, "text": "unknown request"})),
            }
        }
        if !self.lingosoul.plugin_calls.is_empty() {
            let now = Instant::now();
            let Some(host) = self.plugin_host.clone() else {
                return;
            };
            let extensions = &host.runtime().extensions;
            let link = &self.lingosoul.link;
            self.lingosoul
                .plugin_calls
                .retain(|&(id, sequence, deadline)| {
                    if !link.request_pending(id) {
                        extensions.cancel_assistant(sequence);
                        false
                    } else if let Some((ok, text)) = extensions.take_assistant_result(sequence) {
                        link.reply(id, json!({"ok": ok, "text": text}));
                        false
                    } else if now >= deadline {
                        extensions.cancel_assistant(sequence);
                        link.reply(
                            id,
                            json!({"ok": false, "text": "The plugin did not respond in time"}),
                        );
                        false
                    } else {
                        true
                    }
                });
        }
    }

    fn plugin_snapshot(&self, installed: Vec<InstalledPlugin>) -> Value {
        let plugins: Vec<Value> = installed
            .iter()
            .map(|plugin| {
                json!({
                    "id": plugin.id,
                    "name": plugin.display_name(),
                    "version": plugin.version,
                    "description": plugin.display_description(),
                    "enabled": plugin.enabled,
                })
            })
            .collect();
        let name_of = |id: &str| {
            installed.iter().find(|plugin| plugin.id == id).map_or_else(
                || id.to_owned(),
                |plugin| plugin.display_name().into_owned(),
            )
        };
        let (mut tools, mut commands, mut activities) = (Vec::new(), Vec::new(), Vec::new());
        if let Some(host) = &self.plugin_host {
            let extensions = &host.runtime().extensions;
            tools = extensions
                .assistant_tools()
                .into_iter()
                .map(|tool| {
                    json!({
                        "name": tool.id,
                        "plugin": tool.plugin,
                        "plugin_name": name_of(&tool.plugin),
                        "description": tool.description,
                        "schema": serde_json::from_str::<Value>(&tool.schema).unwrap_or(Value::Null),
                    })
                })
                .collect();
            commands = extensions
                .commands()
                .into_iter()
                .filter(|command| command.flags & COMMAND_ENABLED != 0)
                .map(|command| json!({"id": command.id, "title": command.title}))
                .collect();
            if let Some((_, items)) = host.activities_snapshot(u64::MAX) {
                activities = items
                    .into_iter()
                    .filter_map(|activity| match activity.content {
                        ActivityContent::Text(text) => {
                            Some(json!({"title": text.title, "body": text.body}))
                        }
                        _ => None,
                    })
                    .collect();
            }
        }
        json!({
            "ok": true,
            "plugins": plugins,
            "tools": tools,
            "commands": commands,
            "activities": activities,
        })
    }

    fn chat_island_rect(&self) -> Rect {
        self.island_rect(&self.compute_island_layout())
    }

    fn chat_text_input_area(&self) -> Option<winisland_platform::Rect> {
        let rect = self.chat_island_rect();
        let (w, h) = self.lingosoul.panel_size(&self.config);
        let input = self
            .lingosoul
            .chat
            .input_rect(w, h, self.config.expanded_scale);
        let left = rect.left + (rect.width() - w) * 0.5 + input.left;
        Some(winisland_platform::Rect {
            left: left.round() as i32,
            top: (rect.top + input.top).round() as i32,
            right: (left + input.width()).round() as i32,
            bottom: (rect.top + input.top + input.height()).round() as i32,
        })
    }

    fn set_chat_focus(&mut self, focused: bool) {
        self.lingosoul.chat.focused = focused;
        let Some(window) = self.window else { return };
        if !focused {
            crate::platform::window().set_text_input(window.id(), None);
            crate::platform::window().set_plugin_input(window.id(), false, false);
            return;
        }
        crate::platform::window().set_plugin_input(window.id(), false, true);
        let area = self.chat_text_input_area();
        crate::platform::window().set_text_input(window.id(), area);
    }

    pub(super) fn chat_command(&self) -> Option<winisland_platform::PluginCommand> {
        self.lingosoul
            .link
            .is_connected()
            .then(|| winisland_platform::PluginCommand {
                id: CHAT_COMMAND,
                title: winisland_core::i18n::tr("lingosoul_chat_open"),
                enabled: true,
                menu: false,
                hotkey: Some(winisland_platform::Hotkey {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    win: false,
                    key: 'Y',
                }),
            })
    }

    pub(super) fn open_chat_panel(&mut self) {
        if self.expanded {
            self.expanded = false;
            self.reset_page();
        }
        if !self.lingosoul.panel_open {
            self.toggle_chat_panel(true);
        }
        self.set_chat_focus(true);
    }

    /// Opens the chat panel and asks the assistant to look up a place mentioned
    /// in copied text, using the localized search prompt.
    pub(super) fn start_copied_place_search(&mut self, place: &str) {
        self.open_chat_panel();
        let prompt = winisland_core::i18n::tr_args("clipboard_location_query", &[place]);
        if !self.lingosoul.link.ask(&prompt, &[]) {
            log::warn!("LingoSoul: cannot start the copied place search");
        }
    }

    pub(super) fn toggle_chat_panel(&mut self, open: bool) {
        if open {
            self.lingosoul.open_panel();
        } else {
            if self.lingosoul.chat.focused {
                self.set_chat_focus(false);
            }
            self.lingosoul.close_panel();
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub(super) fn dismiss_lingosoul_for_fullscreen(&mut self) -> bool {
        self.lingosoul.hold = None;
        self.lingosoul.hold_fired = false;
        if self.lingosoul.panel_open {
            self.toggle_chat_panel(false);
            // A reply that is still being generated stays parked instead of reopening the
            // long-reply dialog after the panel closes.
            if self.lingosoul.raw == AssistantState::Replying {
                self.lingosoul.parked.get_or_insert_with(Instant::now);
            }
            return true;
        }
        false
    }

    fn manage_lingosoul(&mut self) {
        #[cfg(feature = "lingosoul")]
        self.lingosoul
            .link
            .set_enabled(self.config.lingosoul_enabled);
        let revision = crate::core::assistant::status_revision();
        if self.lingosoul.status_revision != Some(revision) {
            self.lingosoul.status_revision = Some(revision);
            self.refresh_lingosoul_settings();
        }
        if !self.lingosoul.link.is_connected() {
            self.lingosoul.parked = None;
            if self.lingosoul.panel_open {
                self.toggle_chat_panel(false);
            }
        }
        self.update_hold_to_talk();
    }

    #[cfg(feature = "lingosoul")]
    pub(super) fn reload_lingosoul(&mut self) {
        self.lingosoul.link.reload();
    }

    /// An auto- or manually hidden island comes back when an exchange starts, the way it does
    /// for a notification, and hides again once it ends. Fullscreen hiding stays in force.
    pub(super) fn update_assistant_reveal(&mut self, window: &WindowRef) {
        match self.lingosoul.activity_changed() {
            Some(true) if self.is_hidden() && !self.fullscreen_hide_requested() => {
                self.hide.assistant_reveal = true;
                self.springs.hide.velocity = -0.65;
                self.idle_timer = Instant::now();
                log::info!("Island temporarily revealed for LingoSoul");
                window.request_redraw();
            }
            Some(false) if self.hide.assistant_reveal => {
                self.hide.assistant_reveal = false;
                if self.hide.has_hidden_reason() {
                    self.prepare_hide(window);
                }
                window.request_redraw();
            }
            _ => {}
        }
    }

    /// Swiping down on the compact island opens the chat while an assistant is running.
    pub(super) fn open_chat_by_swipe(&mut self) -> bool {
        if !self.lingosoul.link.is_connected() {
            return false;
        }
        self.open_chat_panel();
        true
    }

    #[cfg(feature = "lingosoul")]
    pub(super) fn clear_lingosoul_history(&mut self) {
        if !self.lingosoul.link.clear() {
            crate::core::assistant::clear_history_file();
        }
    }

    #[cfg(feature = "lingosoul")]
    pub(super) fn enroll_lingosoul_voiceprint(&mut self) {
        self.lingosoul.link.enroll_voiceprint();
    }

    #[cfg(feature = "lingosoul")]
    pub(super) fn cancel_lingosoul_voiceprint(&mut self) {
        self.lingosoul.link.cancel_voiceprint();
    }

    fn refresh_lingosoul_settings(&mut self) {
        if let Some(settings) = self.settings.as_mut() {
            settings.mark_items_dirty();
            settings.request_redraw();
        }
    }

    /// Keeps keyboard focus and the window size in step with the panel.
    pub(super) fn sync_chat_focus(&mut self) {
        self.manage_lingosoul();
        let extended = self.lingosoul.panel_extent(&self.config).is_some();
        if extended != self.lingosoul.window_extended {
            self.lingosoul.window_extended = extended;
            self.resize_activity_window();
        }
        let wants = self.lingosoul.chat.focused && self.lingosoul.panel_open;
        if !wants && self.lingosoul.chat.focused {
            self.set_chat_focus(false);
        }
        self.sync_chat_text_input();
        self.send_pending_voice_transcripts();
        if let Some(at) = self.lingosoul.pending_tap
            && at.elapsed() >= DOUBLE_TAP
        {
            self.lingosoul.pending_tap = None;
            self.lingosoul.link.cancel();
        }
        let connected = self.lingosoul.link.is_connected();
        if connected && !self.lingosoul.connected {
            self.lingosoul
                .link
                .set_panel_open(self.lingosoul.panel_open);
            self.lingosoul.retention_sent = None;
        }
        self.lingosoul.connected = connected;
        let retention = &self.config.lingosoul_history_retention;
        if connected && self.lingosoul.retention_sent.as_ref() != Some(retention) {
            let days = retention.parse().unwrap_or(0);
            if self.lingosoul.link.set_retention(days) {
                self.lingosoul.retention_sent = Some(retention.clone());
            }
        }
    }

    /// Mirrors the native editor into the drawn field and handles Enter and Escape from it.
    fn sync_chat_text_input(&mut self) {
        let Some(window) = self.window else { return };
        if !self.lingosoul.chat.focused || !self.lingosoul.panel_open {
            return;
        }
        if let Some(area) = self.chat_text_input_area() {
            crate::platform::window().update_text_input_area(window.id(), area);
        }
        let Some(state) = crate::platform::window().text_input_state(window.id()) else {
            return;
        };
        self.lingosoul
            .chat
            .sync_native(&state.text, state.caret, &state.preedit);
        match crate::platform::window().take_text_input_action(window.id()) {
            Some(TextInputAction::Submit) => self.submit_chat(None),
            Some(TextInputAction::Dismiss) => self.toggle_chat_panel(false),
            None => {}
        }
        // Moving focus to the editor sends a synthetic blur for the overlay window. A real
        // loss of focus is visible here as the editor no longer being the focus window.
        if self.lingosoul.chat.focused && self.lingosoul.panel_open && !state.focused {
            self.lingosoul.chat.mode_menu_open = false;
            self.set_chat_focus(false);
        }
    }

    fn send_pending_voice_transcripts(&mut self) {
        for transcript in self.lingosoul.link.take_voice_transcripts() {
            if !transcript.trim().is_empty() {
                self.submit_chat(Some(&transcript));
            }
        }
    }

    /// Sends the current draft and attachments, optionally appending a panel voice transcript.
    fn submit_chat(&mut self, transcript: Option<&str>) {
        let voice = transcript.map(str::trim).filter(|text| !text.is_empty());
        let (message, attachments) = {
            let chat = &mut self.lingosoul.chat;
            if voice.is_none() && chat.is_empty_input() && !chat.has_attachments() {
                return;
            }
            let mut message = chat.take_input();
            if let Some(voice) = voice {
                if !message.is_empty() {
                    message.push(' ');
                }
                message.push_str(voice);
            }
            let attachments = chat.take_attachments();
            chat.scroll_to_end();
            (message, attachments)
        };
        if message.is_empty() && attachments.is_empty() {
            return;
        }
        let sent = if voice.is_some() {
            self.lingosoul.link.ask_voice(&message, &attachments)
        } else {
            self.lingosoul.link.ask(&message, &attachments)
        };
        if !sent {
            log::warn!("LingoSoul: no assistant to send the message to");
            self.lingosoul.chat.restore_text(&message);
            self.lingosoul.chat.restore_attachments(attachments);
            if let Some(window) = self.window {
                crate::platform::window().set_text_input_text(window.id(), &message);
            }
            return;
        }
        if let Some(window) = self.window {
            crate::platform::window().set_text_input_text(window.id(), "");
        }
    }

    /// Opens the attachment picker and adds the chosen files to the chat input.
    fn pick_chat_attachments(&mut self) {
        let title = winisland_core::i18n::tr("lingosoul_chat_attach_title");
        let images = winisland_core::i18n::tr("lingosoul_chat_attach_filter_images");
        let documents = winisland_core::i18n::tr("lingosoul_chat_attach_filter_documents");
        let all = winisland_core::i18n::tr("lingosoul_chat_attach_filter_all");
        let Some(paths) = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(images, crate::ui::lingosoul_chat::IMAGE_EXTENSIONS)
            .add_filter(documents, crate::ui::lingosoul_chat::DOCUMENT_EXTENSIONS)
            .add_filter(all, &["*"])
            .pick_files()
        else {
            return;
        };
        self.lingosoul.chat.add_paths(paths);
    }

    fn chat_press(&mut self, x: f32, y: f32) -> bool {
        let rect = self.chat_island_rect();
        if !rect.contains(Point::new(x, y)) {
            self.lingosoul.chat.mode_menu_open = false;
            if self.lingosoul.chat.focused {
                self.set_chat_focus(false);
            }
            return false;
        }
        if !self.lingosoul.panel_open {
            self.open_chat_panel();
            return true;
        }
        let (w, h) = self.lingosoul.panel_size(&self.config);
        let left = rect.left + (rect.width() - w) * 0.5;
        let hit = self
            .lingosoul
            .chat
            .hit(x - left, y - rect.top, w, h, self.config.expanded_scale);
        match hit {
            ChatHit::Close => self.toggle_chat_panel(false),
            ChatHit::Clear => {
                self.lingosoul.link.clear();
            }
            ChatHit::Input => self.set_chat_focus(true),
            ChatHit::Attach => self.pick_chat_attachments(),
            ChatHit::Mode => {
                self.lingosoul.chat.mode_menu_open = !self.lingosoul.chat.mode_menu_open;
                // Pressing the overlay moves foreground focus from the layered editor to the
                // input window. Put it back so the next frame does not mistake this click for
                // leaving the chat and immediately close the menu it just opened.
                if self.lingosoul.chat.focused {
                    self.set_chat_focus(true);
                }
            }
            ChatHit::ModeOption(next) => {
                self.lingosoul.chat.mode_menu_open = false;
                if self.lingosoul.chat.focused {
                    self.set_chat_focus(true);
                }
                if next != self.lingosoul.chat.mode && !self.lingosoul.link.set_mode(next) {
                    log::warn!("LingoSoul: cannot switch to {} mode", next.label());
                }
            }
            ChatHit::DismissMode => self.lingosoul.chat.mode_menu_open = false,
            ChatHit::RemoveAttachment(index) => {
                self.lingosoul.chat.remove_attachment(index);
            }
            ChatHit::ClearAttachments => {
                self.lingosoul.chat.clear_attachments();
            }
            ChatHit::Mic => {
                if self.lingosoul.chat.listening || self.lingosoul.chat.thinking {
                    self.lingosoul.link.cancel();
                } else {
                    self.lingosoul.link.listen();
                }
            }
            ChatHit::Panel => {}
        }
        true
    }

    /// Taps on the island while it listens: one tap stops the exchange, two switch to typing.
    /// Neither expands the island.
    fn voice_tap(&mut self, event: &PlatformEvent) -> Option<bool> {
        let (pressed, point) = match event {
            PlatformEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let (px, py) = crate::utils::mouse::get_global_cursor_pos();
                (
                    *state == InputState::Pressed,
                    Point::new((px - self.geom.win_x) as f32, (py - self.geom.win_y) as f32),
                )
            }
            PlatformEvent::Touch {
                phase, position, ..
            } => (
                *phase == TouchPhase::Started,
                Point::new(position.x as f32, position.y as f32),
            ),
            _ => return None,
        };
        if !self.chat_island_rect().contains(point) {
            return None;
        }
        if pressed {
            match self.lingosoul.pending_tap.take() {
                Some(at) if at.elapsed() < DOUBLE_TAP => {
                    self.lingosoul.link.cancel();
                    self.toggle_chat_panel(true);
                    self.set_chat_focus(true);
                }
                _ => self.lingosoul.pending_tap = Some(Instant::now()),
            }
        }
        Some(true)
    }

    /// Routes island input to the reply card and the chat panel; true when consumed.
    pub(super) fn route_lingosoul_input(&mut self, event: &PlatformEvent) -> bool {
        if self.fullscreen_hide_requested() {
            return false;
        }
        if self.route_hold_to_talk(event) {
            return true;
        }
        let voice_visible = !self.lingosoul.panel_open
            && !self.expanded
            && (is_drop(self.lingosoul.state) || is_drop(self.lingosoul.requested));
        if voice_visible && let Some(consumed) = self.voice_tap(event) {
            return consumed;
        }
        let reply_visible =
            self.lingosoul.state == AssistantState::Replying && self.lingosoul.reply.value > 0.5;
        if !self.lingosoul.panel_open && !reply_visible {
            return false;
        }
        let local = || {
            let (px, py) = crate::utils::mouse::get_global_cursor_pos();
            ((px - self.geom.win_x) as f32, (py - self.geom.win_y) as f32)
        };
        let consumed = match event {
            PlatformEvent::MouseInput {
                state: InputState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let (x, y) = local();
                self.chat_press(x, y)
            }
            PlatformEvent::MouseInput { .. } => {
                let (x, y) = local();
                self.chat_island_rect().contains(Point::new(x, y))
            }
            PlatformEvent::Touch {
                phase, position, ..
            } => {
                let (x, y) = (position.x as f32, position.y as f32);
                if *phase == TouchPhase::Started {
                    self.chat_press(x, y)
                } else {
                    self.chat_island_rect().contains(Point::new(x, y))
                }
            }
            PlatformEvent::MouseWheel { delta, .. } if self.lingosoul.panel_open => {
                let (x, y) = local();
                if !self.chat_island_rect().contains(Point::new(x, y)) {
                    return false;
                }
                if self.lingosoul.chat.mode_menu_open {
                    self.lingosoul.chat.mode_menu_open = false;
                    return true;
                }
                let lines = match delta {
                    MouseWheelDelta::Lines { y, .. } => *y,
                    MouseWheelDelta::Pixels { y, .. } => {
                        *y as f32 / (48.0 * self.config.expanded_scale)
                    }
                };
                self.lingosoul.chat.scroll_by(lines);
                true
            }
            _ => false,
        };
        if consumed && let Some(window) = &self.window {
            window.request_redraw();
        }
        consumed
    }

    fn route_hold_to_talk(&mut self, event: &PlatformEvent) -> bool {
        match event {
            PlatformEvent::MouseInput {
                state: InputState::Pressed,
                button: MouseButton::Left,
                ..
            } if cfg!(feature = "lingosoul")
                && self.config.lingosoul_hold_to_talk
                && self.config.lingosoul_enabled
                && self.lingosoul.link.is_connected()
                && !self.expanded
                && !self.springs.expanded_target
                && (self.springs.h.value - self.compact_content_height()).abs()
                    < 2.0 * self.config.compact_scale
                && !self.lingosoul.is_active()
                && !self.is_hidden()
                && !self.components_hidden
                && !self.compact_overlay.is_visible() =>
            {
                let (x, y) = crate::utils::mouse::get_global_cursor_pos();
                let point = Point::new((x - self.geom.win_x) as f32, (y - self.geom.win_y) as f32);
                if self.chat_island_rect().contains(point) {
                    self.lingosoul.hold = Some((Instant::now(), Point::new(x as f32, y as f32)));
                }
            }
            PlatformEvent::MouseInput {
                state: InputState::Released,
                button: MouseButton::Left,
                ..
            } => {
                self.lingosoul.hold = None;
                if std::mem::take(&mut self.lingosoul.hold_fired) {
                    self.is_dragging = false;
                    self.drag_axis = None;
                    return true;
                }
            }
            PlatformEvent::Focused { focused: false, .. } => {
                self.lingosoul.hold = None;
                self.lingosoul.hold_fired = false;
            }
            _ => {}
        }
        false
    }

    fn update_hold_to_talk(&mut self) {
        let Some((started, origin)) = self.lingosoul.hold else {
            return;
        };
        let (x, y) = crate::utils::mouse::get_global_cursor_pos();
        let threshold = (8.0 * self.config.compact_scale).max(6.0);
        let point = Point::new((x - self.geom.win_x) as f32, (y - self.geom.win_y) as f32);
        if self.expanded
            || self.springs.expanded_target
            || self.lingosoul.panel_open
            || !self.config.lingosoul_enabled
            || !self.config.lingosoul_hold_to_talk
            || self.drag_has_moved
            || self.drag_axis.is_some()
            || !crate::utils::mouse::is_left_button_pressed()
            || !self.chat_island_rect().contains(point)
            || (x as f32 - origin.x).abs() > threshold
            || (y as f32 - origin.y).abs() > threshold
        {
            self.lingosoul.hold = None;
            return;
        }
        if started.elapsed() < HOLD_TO_TALK {
            return;
        }
        self.lingosoul.hold = None;
        self.lingosoul.hold_fired = true;
        self.lingosoul.parked = None;
        self.lingosoul.pending_tap = None;
        self.is_dragging = false;
        self.drag_axis = None;
        if self.lingosoul.link.voice_available() {
            self.lingosoul.link.listen();
        } else {
            self.open_chat_panel();
        }
    }
}

pub(super) fn lingosoul_card_radius(w: f32, h: f32, scale: f32) -> f32 {
    crate::utils::shape::expanded_island_radius(w, h, scale).min(h * 0.36)
}

fn thinking_size(config: &AppConfig, compact_h: f32) -> (f32, f32, f32) {
    (
        config.base_width * config.compact_scale * THINKING_WIDTH,
        compact_h,
        compact_h / 2.0,
    )
}

fn search_size(config: &AppConfig) -> (f32, f32, f32) {
    let w = config.base_width.max(SEARCH_MIN_WIDTH) * config.compact_scale;
    let h = config.base_height.max(SEARCH_MIN_HEIGHT) * config.compact_scale;
    (w, h, h / 2.0)
}

fn reply_size(text: &str, config: &AppConfig, compact_h: f32) -> (f32, f32, f32) {
    let scale = config.expanded_scale;
    let w = config.expanded_width * scale;
    let layout = crate::ui::island::lingosoul_reply_layout(text, w, scale);
    let h = layout.height.max(compact_h * 2.6);
    (w, h, lingosoul_card_radius(w, h, scale))
}

/// How long a held-back reply card stays up, matching the agent's own timing.
fn reply_hold(text: &str) -> Duration {
    Duration::from_secs_f32((3.5 + 0.12 * text.chars().count() as f32).min(12.0))
}

fn smooth_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
