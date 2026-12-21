// Modified by MOSS-dev-code, 2026-12;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::fsutil;

const STATE_FILE: &str = "state.json";
const STATE_SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    STATE_SCHEMA
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Unix seconds of the last fully verified manifest check.
    #[serde(default)]
    pub last_check: Option<u64>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub installed_version: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            last_check: None,
            paused: false,
            consecutive_failures: 0,
            installed_version: None,
        }
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn default_state_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("WinIsland").join("updater"),
        _ => std::env::temp_dir().join("WinIsland").join("updater"),
    }
}

pub fn resolve_state_dir(override_dir: Option<&Path>) -> PathBuf {
    match override_dir {
        Some(path) => fsutil::absolute(path),
        None => default_state_dir(),
    }
}

pub fn state_file(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}

pub fn load(dir: &Path) -> State {
    let Ok(bytes) = fs::read(state_file(dir)) else {
        return State::default();
    };
    match serde_json::from_slice::<State>(&bytes) {
        Ok(state) if state.schema == STATE_SCHEMA => state,
        _ => State::default(),
    }
}

pub fn save(dir: &Path, state: &State) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    fsutil::atomic_write(&state_file(dir), &bytes, true)
}
