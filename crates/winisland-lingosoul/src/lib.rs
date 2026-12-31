// Modified by MOSS-dev-code, 2026-12;
mod config;
mod conversation;
mod history;
mod memory;
mod models;
mod runtime;
mod speech;
mod tools;
mod voice;
mod voiceprint;
mod wake;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::oneshot;
use winisland_core::assistant::{
    AssistantCommand, AssistantProgress, AssistantSnapshot, ChatMessage, ModelState,
    VoiceprintStatus,
};

pub use config::{
    AgentSettings, ApiFormat, AssistantSettings, LlmSettings, Settings, VoiceprintSettings,
};
pub use runtime::Assistant;
pub use winisland_core::assistant::AssistantMode;

/// Internal command-line switch used to run document extraction in a separate process, so a
/// malformed PDF cannot take down the assistant with it.
pub const DOCUMENT_EXTRACT_ARG: &str = "--extract-document";

/// Extracts a document's text for the isolated extractor process.
pub fn extract_document(
    path: &std::path::Path,
    extension: &str,
) -> Result<(String, Option<String>), String> {
    conversation::extract_document(path, extension)
}

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub models: PathBuf,
}

impl Paths {
    pub fn history(&self) -> PathBuf {
        self.config.with_file_name("history.jsonl")
    }

    pub fn memory(&self) -> PathBuf {
        self.config.with_file_name("memory.json")
    }

    pub fn prompts(&self) -> PathBuf {
        self.config.with_file_name("prompts")
    }

    pub fn voiceprint(&self) -> PathBuf {
        self.config.with_file_name("voiceprint.json")
    }
}

pub enum Event {
    Snapshot(AssistantSnapshot),
    Command(AssistantCommand),
    History(Vec<ChatMessage>),
    VoiceAvailable(bool),
    /// A panel microphone transcription waiting for the chat UI to submit it with its draft.
    VoiceTranscript(String),
    /// The live retrieval stage of a web-assisted answer.
    Progress(AssistantProgress),
    Models(ModelState),
    Voiceprint(VoiceprintStatus),
    Error(String),
    Stopped,
}

pub trait Host: Send + Sync {
    fn emit(&self, event: Event);
    fn request(&self, body: Value) -> oneshot::Receiver<Value>;
    fn language(&self) -> String;
    fn local_time(&self) -> String;
    fn open_app(&self, name: &str) -> Result<String, String>;
    fn open_url(&self, url: &str) -> Result<(), String>;
    fn media_control(&self, action: &str, percent: Option<u64>) -> Result<(), String>;
    fn media_status(&self) -> Result<Value, String>;
    fn media_seek(&self, position_seconds: f64) -> Result<Value, String>;
    fn clipboard_read(&self, max_chars: usize) -> Result<String, String>;
    fn clipboard_write(&self, text: &str) -> Result<(), String>;
    /// Decodes an image with the OS imaging stack as a fallback for formats the built-in
    /// decoder does not support, scales its longest side to at most `max_side`, flattens
    /// transparency onto white, and returns JPEG bytes. Blocking; call off the UI thread.
    fn decode_image(&self, path: &std::path::Path, max_side: u32) -> Result<Vec<u8>, String>;
    fn computer_use(&self, method: &str, params: Value) -> Result<Value, String>;
    fn set_computer_use_animations(&self, enabled: bool);
    fn computer_use_clear_animations(&self);
    fn computer_use_activity_notice(&self) -> Option<String>;
}

pub type SharedHost = Arc<dyn Host>;

pub fn models_ready(paths: &Paths) -> bool {
    models::ready(&paths.models)
}

pub fn initialize_prompts(paths: &Paths) -> Result<(), String> {
    conversation::initialize_prompts(paths)
}

pub fn memory_count(paths: &Paths) -> usize {
    memory::count(&paths.memory())
}

pub fn clear_memory(paths: &Paths) -> Result<(), String> {
    memory::clear(&paths.memory())
}
