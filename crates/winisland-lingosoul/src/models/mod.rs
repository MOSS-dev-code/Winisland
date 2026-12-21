// Modified by MOSS-dev-code, 2026-12;
use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct Model {
    files: BTreeMap<String, u64>,
}

fn catalog() -> Result<Vec<Model>, String> {
    serde_json::from_str(include_str!("../../resources/models.json"))
        .map_err(|error| error.to_string())
}

fn present(root: &Path, model: &Model) -> bool {
    model.files.iter().all(|(file, size)| {
        std::fs::metadata(root.join(file))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == *size)
    })
}

/// The speech models ship with the application. Voice is available only when every
/// required file is present at its bundled size; nothing is downloaded at runtime.
pub(crate) fn ready(root: &Path) -> bool {
    catalog().is_ok_and(|models| models.iter().all(|model| present(root, model)))
}
