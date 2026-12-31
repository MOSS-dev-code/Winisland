// Modified by MOSS-dev-code, 2026-12;
use std::path::PathBuf;
use std::sync::Arc;

pub const MAX_CHAT_ATTACHMENTS: usize = 6;

/// The user-selected operating scope for MOSS. Chat only holds a conversation
/// and searches the web; Work unlocks the tools that can change the computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AssistantMode {
    #[default]
    Chat,
    Work,
}

impl AssistantMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Work => "Work",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    File,
}

/// A file the user attached to a chat message. Only the descriptor travels through the
/// assistant link; attachment contents are read and limited by the assistant worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatAttachment {
    pub path: PathBuf,
    pub name: String,
    pub kind: AttachmentKind,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssistantState {
    #[default]
    Idle,
    Listening,
    Thinking,
    /// Answering after the assistant began consulting web sources. The island keeps this
    /// appearance through later reasoning and tool rounds until the reply is ready.
    Searching,
    Speaking,
    Replying,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssistantSnapshot {
    pub state: AssistantState,
    pub mode: AssistantMode,
    /// Loudness of the voice while listening, 0 silent .. 1 loud.
    pub level: f32,
    /// Spectral brightness of the voice, 0 dark .. 1 bright; 0 when silent.
    pub brightness: f32,
    /// Voiced pitch, 0 low .. 1 high; 0 when silent or unvoiced.
    pub pitch: f32,
    pub text: Arc<str>,
    pub listening: bool,
}

/// The truthful activity currently being performed during a web-assisted answer. These are
/// retrieval stages reported by the assistant runtime, not its private chain of thought.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistantProgress {
    pub title: Arc<str>,
    pub detail: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub from_user: bool,
    pub text: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantCommand {
    Timer(u64),
    OpenChat,
}

#[derive(Clone, Debug)]
pub enum AssistantInput {
    Ask {
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    /// A transcribed panel microphone request, carrying any draft and attachments with it.
    AskVoice {
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    Clear,
    Listen,
    Cancel,
    Panel(bool),
    SetMode(AssistantMode),
    Retention(u64),
    EnrollVoiceprint,
    CancelVoiceprint,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ModelState {
    #[default]
    Missing,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoiceprintStatus {
    pub enrolled: bool,
    pub recording: bool,
    pub accepted: u8,
    pub total: u8,
    pub samples: u8,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssistantStatus {
    pub enabled: bool,
    pub voice_available: bool,
    pub models: ModelState,
    pub error: Option<String>,
    pub voiceprint: VoiceprintStatus,
}
