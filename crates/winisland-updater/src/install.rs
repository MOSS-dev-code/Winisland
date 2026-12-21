// Modified by MOSS-dev-code, 2026-12;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::crypto::hex_encode;
use crate::failure::Failure;
use crate::fsutil::{self, TEMP_PREFIX};
use crate::manifest::{Manifest, is_safe_relative_path};
use crate::win32;

const JOURNAL_SCHEMA: u32 = 1;
const JOURNAL_FILE: &str = "update-journal.json";

static NONCE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct InstallEnv {
    pub state_dir: PathBuf,
    pub install_dir: PathBuf,
    pub running_exe_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    Clean,
    RolledBack,
    CleanedCommitted,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalEntry {
    path: String,
    existed: bool,
    backup: Option<String>,
    size: u64,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    schema: u32,
    txid: String,
    phase: String,
    install_dir: String,
    backup_dir: String,
    self_rel: Option<String>,
    self_old_path: Option<String>,
    entries: Vec<JournalEntry>,
}

struct InstallPlan {
    entry: JournalEntry,
    target: PathBuf,
    is_self: bool,
}

pub fn journal_path(state_dir: &Path) -> PathBuf {
    state_dir.join(JOURNAL_FILE)
}

fn new_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = NONCE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}", nanos as u64, seq)
}

fn write_journal(state_dir: &Path, journal: &Journal) -> io::Result<()> {
    let bytes = serde_json::to_vec(journal).map_err(io::Error::other)?;
    fsutil::atomic_write(&journal_path(state_dir), &bytes, true)
}

fn self_old_path(env: &InstallEnv, self_rel: &str, txid: &str) -> PathBuf {
    env.install_dir
        .join(format!("{self_rel}.old-{}-{txid}", std::process::id()))
}

/// Removes the journal first and only then the backups: an "applying" journal
/// must never outlive the data needed to roll it back.
fn cleanup_journal_artifacts(journal: &Journal, state_dir: &Path) {
    if fsutil::remove_file_if_exists(&journal_path(state_dir)).is_err() {
        return;
    }
    let _ = fs::remove_dir_all(&journal.backup_dir);
}

fn journal_is_trustworthy(journal: &Journal, state_dir: &Path) -> bool {
    if journal.schema != JOURNAL_SCHEMA
        || !matches!(journal.phase.as_str(), "applying" | "committed")
    {
        return false;
    }
    let install_dir = Path::new(&journal.install_dir);
    let backup_dir = Path::new(&journal.backup_dir);
    if !install_dir.is_absolute() || !backup_dir.is_absolute() {
        return false;
    }
    if backup_dir.parent() != Some(state_dir) {
        return false;
    }
    let backup_name_ok = backup_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("backup-"));
    if !backup_name_ok || journal.entries.is_empty() {
        return false;
    }
    for entry in &journal.entries {
        if !is_safe_relative_path(&entry.path) {
            return false;
        }
        if let Some(backup) = &entry.backup
            && !Path::new(backup).starts_with(backup_dir)
        {
            return false;
        }
    }
    if let Some(self_rel) = &journal.self_rel {
        if !is_safe_relative_path(self_rel) || self_rel.contains('/') {
            return false;
        }
        let Some(old_path) = &journal.self_old_path else {
            return false;
        };
        let old_path = Path::new(old_path);
        if old_path.parent() != Some(install_dir) {
            return false;
        }
        let expected_prefix = format!("{self_rel}.old-");
        let name_ok = old_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&expected_prefix));
        if !name_ok {
            return false;
        }
    }
    true
}

/// Restores the old updater image. If the old image was never renamed away the
/// target is still the old updater and nothing needs to happen. If the target
/// holds the new (possibly running) updater it is moved aside first, then the
/// preserved old image is moved back to the original path.
fn rollback_self_on_disk(
    install_dir: &Path,
    self_rel: &str,
    old_path: &Path,
    txid: &str,
) -> Result<(), ()> {
    if !old_path.exists() {
        return Ok(());
    }
    let target = install_dir.join(self_rel);
    if target.exists() {
        let rollback =
            install_dir.join(format!("{self_rel}.rollback-{}-{txid}", std::process::id()));
        win32::move_file_new(&target, &rollback).map_err(|_| ())?;
    }
    win32::move_file_new(old_path, &target).map_err(|_| ())
}

fn rollback_journal(journal: &Journal) -> Result<(), ()> {
    let install_dir = Path::new(&journal.install_dir);
    let mut all_ok = true;
    for entry in &journal.entries {
        if journal.self_rel.as_deref() == Some(entry.path.as_str()) {
            continue;
        }
        let target = install_dir.join(&entry.path);
        let outcome = if entry.existed {
            match entry.backup.as_deref() {
                Some(backup) => {
                    fsutil::copy_atomic(Path::new(backup), &target, true).map_err(|_| ())
                }
                None => Err(()),
            }
        } else {
            fsutil::remove_file_if_exists(&target).map_err(|_| ())
        };
        if outcome.is_err() {
            all_ok = false;
        }
    }
    if let (Some(self_rel), Some(old_path)) = (
        journal.self_rel.as_deref(),
        journal.self_old_path.as_deref(),
    ) && rollback_self_on_disk(install_dir, self_rel, Path::new(old_path), &journal.txid)
        .is_err()
    {
        all_ok = false;
    }
    if all_ok { Ok(()) } else { Err(()) }
}

/// Inspects the persistent journal at startup. An uncommitted transaction is
/// rolled back from its backups; a committed transaction is never rolled back
/// and only has its remaining cleanup finished.
pub fn recover_pending(state_dir: &Path) -> Recovery {
    let path = journal_path(state_dir);
    let Ok(bytes) = fs::read(&path) else {
        return Recovery::Clean;
    };
    let Ok(journal) = serde_json::from_slice::<Journal>(&bytes) else {
        return Recovery::Failed;
    };
    if !journal_is_trustworthy(&journal, state_dir) {
        return Recovery::Failed;
    }
    if journal.phase == "committed" {
        cleanup_journal_artifacts(&journal, state_dir);
        return Recovery::CleanedCommitted;
    }
    match rollback_journal(&journal) {
        Ok(()) => {
            cleanup_journal_artifacts(&journal, state_dir);
            Recovery::RolledBack
        }
        Err(()) => Recovery::Failed,
    }
}

fn is_old_updater_image(name: &str) -> bool {
    name.starts_with("WinIslandUpdater.exe.old-")
        || name.starts_with("WinIslandUpdater.exe.rollback-")
}

/// Startup cleanup that is only safe once no pending journal remains: orphaned
/// backup directories, our temp files, and old updater images left by a
/// previously running process. Unrelated files are never touched.
pub fn cleanup_startup(env: &InstallEnv) {
    if !journal_path(&env.state_dir).exists()
        && let Ok(entries) = fs::read_dir(&env.state_dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with("backup-")
                && entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    fsutil::remove_our_temps(&env.state_dir);
    fsutil::remove_our_temps(&env.install_dir);
    if let Ok(entries) = fs::read_dir(&env.install_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if is_old_updater_image(name)
                && entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn write_verified_copy(
    source: &Path,
    temp: &Path,
    expected_size: u64,
    expected_sha256: [u8; 32],
) -> Result<(), Failure> {
    let read_failed = Failure::new("install_read_failed", "无法读取已验证的更新文件");
    let write_failed = Failure::new("install_write_failed", "无法写入更新文件");
    let verify_failed = Failure::new("install_verify_failed", "更新文件校验失败");
    let mut input = File::open(source).map_err(|_| read_failed)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(temp)
        .map_err(|_| Failure::new("install_prepare_failed", "无法准备更新目标目录"))?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer).map_err(|_| read_failed)?;
        if read == 0 {
            break;
        }
        written = written.saturating_add(read as u64);
        if written > expected_size {
            return Err(verify_failed);
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|_| write_failed)?;
    }
    output.sync_all().map_err(|_| write_failed)?;
    drop(output);
    let digest: [u8; 32] = hasher.finalize().into();
    if written != expected_size || digest != expected_sha256 {
        return Err(verify_failed);
    }
    Ok(())
}

/// Copies one verified staging file into a same-directory temp file, verifies
/// the bytes while copying, flushes, and atomically replaces the target. The
/// destination is never truncated in place.
fn install_verified_file(
    source: &Path,
    destination: &Path,
    expected_size: u64,
    expected_sha256: [u8; 32],
    txid: &str,
    index: usize,
) -> Result<(), Failure> {
    let prepare = Failure::new("install_prepare_failed", "无法准备更新目标目录");
    let Some(parent) = destination.parent() else {
        return Err(prepare);
    };
    fs::create_dir_all(parent).map_err(|_| prepare)?;
    let temp = parent.join(format!("{TEMP_PREFIX}{txid}-{index}"));
    let result = (|| -> Result<(), Failure> {
        write_verified_copy(source, &temp, expected_size, expected_sha256)?;
        win32::move_file_replace(&temp, destination)
            .map_err(|_| Failure::new("install_replace_failed", "无法替换更新目标文件"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// In-process rollback of the files this attempt already replaced, newest first.
/// The journal is removed before its backups, so a crash mid-cleanup can never
/// leave an "applying" journal without backups.
fn rollback_replaced(
    env: &InstallEnv,
    journal: &Journal,
    plans: &[InstallPlan],
    replaced: &[usize],
    self_replaced: bool,
) -> bool {
    let mut all_ok = true;
    for &index in replaced.iter().rev() {
        let plan = &plans[index];
        if plan.is_self {
            continue;
        }
        let outcome = if plan.entry.existed {
            match plan.entry.backup.as_deref() {
                Some(backup) => fsutil::copy_atomic(Path::new(backup), &plan.target, true),
                None => Err(io::Error::other("missing backup")),
            }
        } else {
            fsutil::remove_file_if_exists(&plan.target)
        };
        if outcome.is_err() {
            all_ok = false;
        }
    }
    if self_replaced {
        let restored = match (
            journal.self_rel.as_deref(),
            journal.self_old_path.as_deref(),
        ) {
            (Some(self_rel), Some(old_path)) => {
                let target = env.install_dir.join(self_rel);
                let old = Path::new(old_path);
                // The new updater at `target` is not running; the old image is.
                let removed = match fs::remove_file(&target) {
                    Ok(()) => true,
                    Err(_) => !target.exists(),
                };
                removed && win32::move_file_new(old, &target).is_ok()
            }
            _ => false,
        };
        if !restored {
            all_ok = false;
        }
    }
    if !all_ok {
        return false;
    }
    if fsutil::remove_file_if_exists(&journal_path(&env.state_dir)).is_err() {
        return false;
    }
    let _ = fs::remove_dir_all(&journal.backup_dir);
    true
}

/// Installs every signed file from the verified staging directory as one
/// rollback-capable transaction. The running updater image is replaced last.
pub fn install_transaction(
    env: &InstallEnv,
    manifest: &Manifest,
    staging_dir: &Path,
) -> Result<(), Failure> {
    // A leftover journal means an earlier rollback did not finish. Recover first;
    // this attempt then fails so the following attempt starts from a clean state.
    if journal_path(&env.state_dir).exists() {
        return match recover_pending(&env.state_dir) {
            Recovery::Failed => Err(Failure::new("recovery_failed", "无法恢复上次未完成的更新")),
            _ => Err(Failure::new(
                "recovered_before_retry",
                "已回滚上次未完成的安装",
            )),
        };
    }
    let backup_failed = Failure::new("backup_failed", "旧版本备份失败");
    let journal_failed = Failure::new("journal_write_failed", "更新事务记录失败");

    let self_rel: Option<String> = manifest
        .files
        .iter()
        .find(|file| {
            !file.path.contains('/') && file.path.eq_ignore_ascii_case(&env.running_exe_name)
        })
        .map(|file| file.path.clone());
    let txid = new_nonce();
    let backup_dir = env.state_dir.join(format!("backup-{txid}"));
    let old_self = self_rel.as_ref().map(|rel| self_old_path(env, rel, &txid));

    // Snapshot every target and back up existing files before modifying anything.
    let mut plans: Vec<InstallPlan> = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        let is_self = self_rel.as_deref() == Some(file.path.as_str());
        let target = env.install_dir.join(&file.path);
        let existed = match fs::symlink_metadata(&target) {
            Ok(meta) => {
                if !meta.file_type().is_file() || meta.file_type().is_symlink() {
                    return Err(Failure::new(
                        "install_target_invalid",
                        "更新目标文件状态异常",
                    ));
                }
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => {
                return Err(Failure::new(
                    "install_target_invalid",
                    "无法读取更新目标文件状态",
                ));
            }
        };
        if is_self && !existed {
            return Err(Failure::new(
                "install_target_invalid",
                "无法定位正在运行的更新器",
            ));
        }
        plans.push(InstallPlan {
            entry: JournalEntry {
                path: file.path.clone(),
                existed,
                backup: None,
                size: file.size,
                sha256: hex_encode(&file.sha256),
            },
            target,
            is_self,
        });
    }

    if fs::create_dir_all(&backup_dir).is_err() {
        return Err(backup_failed);
    }
    for plan in plans.iter_mut() {
        if plan.is_self || !plan.entry.existed {
            continue;
        }
        let backup_path = backup_dir.join(&plan.entry.path);
        if fsutil::copy_atomic(&plan.target, &backup_path, true).is_err() {
            let _ = fs::remove_dir_all(&backup_dir);
            return Err(backup_failed);
        }
        plan.entry.backup = Some(backup_path.to_string_lossy().into_owned());
    }

    let mut journal = Journal {
        schema: JOURNAL_SCHEMA,
        txid: txid.clone(),
        phase: "applying".to_string(),
        install_dir: env.install_dir.to_string_lossy().into_owned(),
        backup_dir: backup_dir.to_string_lossy().into_owned(),
        self_rel: self_rel.clone(),
        self_old_path: old_self
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        entries: plans.iter().map(|plan| plan.entry.clone()).collect(),
    };
    if write_journal(&env.state_dir, &journal).is_err() {
        let _ = fs::remove_dir_all(&backup_dir);
        return Err(journal_failed);
    }

    // Replace all non-updater files first.
    let mut replaced: Vec<usize> = Vec::with_capacity(plans.len());
    for (index, plan) in plans.iter().enumerate() {
        if plan.is_self {
            continue;
        }
        let source = staging_dir.join(&plan.entry.path);
        let spec = &manifest.files[index];
        if let Err(failure) =
            install_verified_file(&source, &plan.target, spec.size, spec.sha256, &txid, index)
        {
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(failure);
        }
        replaced.push(index);
    }

    // Self-update: the running image is renamed within the same directory, then
    // the pre-verified new updater is moved into the original path.
    let mut self_replaced = false;
    if self_rel.is_some() {
        let Some(old_path) = old_self.as_deref() else {
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(Failure::new(
                "install_target_invalid",
                "无法定位正在运行的更新器",
            ));
        };
        let Some(index) = plans.iter().position(|plan| plan.is_self) else {
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(Failure::new(
                "install_target_invalid",
                "无法定位正在运行的更新器",
            ));
        };
        let spec = &manifest.files[index];
        let source = staging_dir.join(&spec.path);
        let target = &plans[index].target;
        let temp = env.install_dir.join(format!("{TEMP_PREFIX}{txid}-self"));
        if let Err(failure) = write_verified_copy(&source, &temp, spec.size, spec.sha256) {
            let _ = fs::remove_file(&temp);
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(failure);
        }
        // Renaming a running executable inside its own directory is permitted;
        // overwriting it in place is not. The new file is already flushed.
        if win32::move_file_new(target, old_path).is_err() {
            let _ = fs::remove_file(&temp);
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(Failure::new(
                "self_rename_failed",
                "无法切换正在运行的更新器",
            ));
        }
        if win32::move_file_replace(&temp, target).is_err() {
            let _ = win32::move_file_new(old_path, target);
            let _ = fs::remove_file(&temp);
            let _ = rollback_replaced(env, &journal, &plans, &replaced, false);
            return Err(Failure::new(
                "self_replace_failed",
                "无法替换正在运行的更新器",
            ));
        }
        replaced.push(index);
        self_replaced = true;
    }

    // Commit point: after this atomic journal write the new deployment is final
    // and startup recovery must never roll it back.
    journal.phase = "committed".to_string();
    if write_journal(&env.state_dir, &journal).is_err() {
        let _ = rollback_replaced(env, &journal, &plans, &replaced, self_replaced);
        return Err(Failure::new("commit_failed", "无法提交更新事务"));
    }

    // Committed: cleanup failures are harmless. The old updater image stays
    // locked until this process exits and is removed by the next startup.
    let _ = fsutil::remove_file_if_exists(&journal_path(&env.state_dir));
    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}
