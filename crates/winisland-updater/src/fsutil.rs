// Modified by MOSS-dev-code, 2026-12;
use std::fs::{self, File, OpenOptions};

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::win32;

pub const TEMP_PREFIX: &str = ".wi-tmp-";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Makes a path absolute without resolving symlinks, so paths that do not exist
/// yet (journal, backups, report) keep their intended location.
pub fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path.to_path_buf(),
    }
}

fn parent_or_dot(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn short_name(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    name.chars().take(40).collect()
}

fn temp_sibling(parent: &Path, base: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{TEMP_PREFIX}{}-{seq}-{base}", std::process::id()))
}

/// Flushes `bytes` into a same-directory temp file and atomically replaces `path`.
pub fn atomic_write(path: &Path, bytes: &[u8], create_parents: bool) -> io::Result<()> {
    let parent = parent_or_dot(path);
    if create_parents {
        fs::create_dir_all(&parent)?;
    }
    let tmp = temp_sibling(&parent, &short_name(path));
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        win32::move_file_replace(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copies `source` through a same-directory temp file and atomically replaces
/// `destination`. The temp file is flushed before the replace.
pub fn copy_atomic(source: &Path, destination: &Path, create_parents: bool) -> io::Result<()> {
    let parent = parent_or_dot(destination);
    if create_parents {
        fs::create_dir_all(&parent)?;
    }
    let tmp = temp_sibling(&parent, &short_name(destination));
    let result = (|| -> io::Result<()> {
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        drop(output);
        win32::move_file_replace(&tmp, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn file_len(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|meta| meta.len())
}

pub fn remove_file_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Removes leftovers of our own same-directory temp files. Only names carrying
/// the private `.wi-tmp-` prefix are touched.
pub fn remove_our_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(TEMP_PREFIX)
            && entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}
