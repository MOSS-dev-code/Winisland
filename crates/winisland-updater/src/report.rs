// Modified by MOSS-dev-code, 2026-12;
use std::path::Path;

use serde_json::Value;

use crate::fsutil;

/// Writes the JSON report through a same-directory temp file and an atomic
/// replace, so the main program never observes a half-written report.
pub fn write(path: Option<&Path>, value: &Value) -> bool {
    let Some(path) = path else {
        return true;
    };
    let Ok(bytes) = serde_json::to_vec(value) else {
        return false;
    };
    fsutil::atomic_write(path, &bytes, true).is_ok()
}
