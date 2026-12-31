// Modified by MOSS-dev-code, 2026-12;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use winisland_core::assistant::AssistantMode;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ApiFormat {
    #[default]
    Openai,
    #[serde(alias = "claude")]
    Anthropic,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct LlmSettings {
    #[serde(alias = "provider")]
    pub format: ApiFormat,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub proxy: String,
    pub timeout_secs: u64,
    pub max_tokens: u32,
    pub prompt_file: PathBuf,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            format: ApiFormat::Openai,
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            proxy: String::new(),
            timeout_secs: 60,
            max_tokens: 4096,
            prompt_file: PathBuf::new(),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct AssistantSettings {
    pub name: String,
    /// Mode selected when a new assistant session starts.
    pub default_mode: AssistantMode,
    pub wake_words: Vec<String>,
    /// 0..=100. Higher values accept weaker wake-word evidence and boost the phrase.
    pub wake_sensitivity: u8,
    pub allow_media_tools: bool,
    pub allow_clipboard_tools: bool,
    pub allow_web_tools: bool,
    pub allow_computer_use: bool,
    pub allow_computer_screenshots: bool,
    pub allow_computer_animations: bool,
    pub preserve_running_tasks: bool,
    pub memory_enabled: bool,
    pub memory_scan_computer: bool,
    pub memory_auto_extract: bool,
}

impl Default for AssistantSettings {
    fn default() -> Self {
        Self {
            name: "550W·MOSS".into(),
            default_mode: AssistantMode::Work,
            wake_words: vec!["你好MOSS".into(), "Hey MOSS".into()],
            wake_sensitivity: 75,
            allow_media_tools: true,
            allow_clipboard_tools: true,
            allow_web_tools: true,
            allow_computer_use: true,
            allow_computer_screenshots: true,
            allow_computer_animations: true,
            preserve_running_tasks: true,
            memory_enabled: true,
            memory_scan_computer: true,
            memory_auto_extract: true,
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct VoiceprintSettings {
    pub enabled: bool,
    pub threshold: f32,
}

impl Default for VoiceprintSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: 0.5,
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct AgentSettings {
    pub enabled: bool,
    pub workspaces: Vec<PathBuf>,
    pub read_directories: Vec<PathBuf>,
    pub allow_read: bool,
    pub allow_write: bool,
    pub allow_execute: bool,
    pub command_timeout_secs: u64,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            workspaces: Vec::new(),
            read_directories: Vec::new(),
            allow_read: true,
            allow_write: false,
            allow_execute: false,
            command_timeout_secs: 60,
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub assistant: AssistantSettings,
    pub llm: LlmSettings,
    pub local_agent: AgentSettings,
    pub voiceprint: VoiceprintSettings,
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut value: toml::Value = toml::from_str(&text)
                    .map_err(|error: toml::de::Error| error.message().to_owned())?;
                let migrated = migrate_legacy_workspace(&mut value);
                let settings =
                    Self::deserialize(value).map_err(|error| error.message().to_owned())?;
                if migrated && let Err(error) = settings.save(path) {
                    log::warn!("LingoSoul could not persist the workspace migration: {error}");
                }
                Ok(settings)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|error| error.to_string())?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        temporary
            .write_all(text.as_bytes())
            .map_err(|error| error.to_string())?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temporary
            .persist(path)
            .map(|_| ())
            .map_err(|error| error.error.to_string())
    }
}

/// Moves the former single `local_agent.workspace` into `workspaces` and removes
/// the legacy key before saving, so older installations gain the list UI intact.
fn migrate_legacy_workspace(value: &mut toml::Value) -> bool {
    let Some(agent) = value
        .get_mut("local_agent")
        .and_then(toml::Value::as_table_mut)
    else {
        return false;
    };
    let Some(legacy) = agent.remove("workspace") else {
        return false;
    };
    let mut workspaces = agent
        .get("workspaces")
        .and_then(toml::Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(toml::Value::as_str)
                .filter(|path| !path.is_empty())
                .map(|path| toml::Value::String(path.to_owned()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Some(path) = legacy.as_str().filter(|path| !path.is_empty())
        && !workspaces.iter().any(|entry| entry.as_str() == Some(path))
    {
        workspaces.insert(0, toml::Value::String(path.to_owned()));
    }
    agent.insert("workspaces".into(), toml::Value::Array(workspaces));
    true
}
