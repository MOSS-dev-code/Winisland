// Modified by MOSS-dev-code, 2026-12;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const FILE: &str = "cua-permissions.json";

#[derive(Default, Deserialize, Serialize)]
struct Permissions {
    #[serde(default)]
    allowed: Vec<AllowedApp>,
}

#[derive(Clone, Deserialize, Serialize)]
struct AllowedApp {
    identity: String,
    name: String,
}

fn path() -> PathBuf {
    crate::platform::shell().config_dir().join(FILE)
}

fn load() -> Permissions {
    let path = path();
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(permissions) => permissions,
            Err(error) => {
                log::warn!("Cannot parse Computer Use permissions: {error}");
                Permissions::default()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Permissions::default(),
        Err(error) => {
            log::warn!("Cannot read Computer Use permissions: {error}");
            Permissions::default()
        }
    }
}

fn save(permissions: &Permissions) -> Result<(), String> {
    let path = path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(permissions).map_err(|error| error.to_string())?;
    std::fs::write(&path, text).map_err(|error| error.to_string())
}

pub(crate) fn is_allowed(identity: &str) -> bool {
    load()
        .allowed
        .iter()
        .any(|application| application.identity == identity)
}

pub(crate) fn remember(identity: &str, name: &str) -> Result<(), String> {
    let mut permissions = load();
    permissions
        .allowed
        .retain(|application| application.identity != identity);
    permissions.allowed.push(AllowedApp {
        identity: identity.to_owned(),
        name: name.to_owned(),
    });
    save(&permissions)
}

pub(crate) fn remembered_count() -> usize {
    load().allowed.len()
}

pub(crate) fn clear() -> Result<(), String> {
    match std::fs::remove_file(path()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
