// Modified by MOSS-dev-code, 2026-12;
//! Update workflow and report contract.
//!
//! The updater writes at most one JSON report per invocation to `--report`, via
//! a same-directory temp file and an atomic replace. `message` fields are fixed
//! Chinese strings and never contain paths, URLs, version listings from the
//! network, or any other machine data.
//!
//! | `status` | exit | fields | meaning |
//! |---|---|---|---|
//! | `up_to_date` | 0 | `current`, `remote` | The verified manifest is not newer than `--current-version` (same, older, or downgrade refused); nothing was touched. |
//! | `check_failed` | 1 manual, 0 auto | `message`, `code` | Fetching or validating the manifest failed. `last_check` is not advanced. |
//! | `declined` | 0 | `version` | A new version exists but the user did not approve it (or `--quiet` without `--yes` suppressed the dialog). Nothing was downloaded or closed. |
//! | `updated` | 0 | `from`, `to`, `version`, `state_saved` | The new deployment was committed, `WinIsland.exe` was started, and the updater exits. |
//! | `installed_restart_failed` | 1 | `from`, `to`, `version`, `message`, `state_saved` | The update was committed but starting `WinIsland.exe` failed after several attempts. Never rolled back. |
//! | `update_failed` | 1 | `version`, `message`, `paused`, `failures`, `code` | The fourth consecutive attempt failed; `paused` is persisted as `true` and the automatic updater stays offline until a manual check. |
//! | `not_due` | 0 | `next_check` | Auto mode only: the persisted `last_check` is younger than the interval. No network access. |
//! | `paused` | 0 | none | Auto mode only: the persisted pause is active. No network access. |
//! | `busy` | 0 | none | Another updater instance holds the session mutex. Nothing was touched. |
//! | `recovered` | 0 | `message` | An uncommitted journal from a crashed run was rolled back at startup; this invocation stops without further work. |
//!
//! Usage errors exit with code 2 and write no report. Signing mode never writes a
//! report. `state_saved` reports whether the post-commit state write succeeded:
//! `false` never changes the committed outcome or rolls an update back; it only
//! means a later automatic run may re-check earlier than the interval because
//! `last_check`/failure counters could not be persisted.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::json;
use url::Url;

use crate::archive;
use crate::args::{DEFAULT_CLOSE_TIMEOUT_MS, DEFAULT_RETRY_BASE_MS, Mode, UpdateArgs};
use crate::download;
use crate::failure::Failure;
use crate::fsutil;
use crate::install::{self, InstallEnv, Recovery};
use crate::manifest::{self, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES, Manifest, Version};
use crate::net::{self, Net};
use crate::report;
use crate::state;
use crate::win32::{self, OwnedHandle};

/// Stable manifest asset on the latest published GitHub release. Every release
/// must publish a signed manifest, its detached signature, and the archive it
/// references; loopback verification overrides this source from the CLI only.
const COMPILED_MANIFEST_URL: Option<&str> =
    Some("https://github.com/MOSS-dev-code/Winisland/releases/latest/download/manifest.json");

const MAX_ATTEMPTS: u32 = 4;

enum ManifestSource {
    Ready(Url),
    Missing,
    Invalid,
}

fn write_error(message: &str) {
    let _ = writeln!(std::io::stderr(), "WinIslandUpdater: {message}");
}

/// Decides where the manifest comes from and enforces that every test override is
/// usable only when the effective manifest URL is a loopback endpoint.
fn prepare_source(args: &UpdateArgs) -> Result<ManifestSource, String> {
    let source = if let Some(text) = &args.manifest_url {
        let url = Url::parse(text).map_err(|_| "更新地址无效".to_string())?;
        net::validate_manifest_endpoint(&url, true)
            .map_err(|_| "--manifest-url 仅限本机 loopback 测试使用".to_string())?;
        ManifestSource::Ready(url)
    } else {
        match COMPILED_MANIFEST_URL
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            Some(text) => match Url::parse(text) {
                Ok(url) => match net::validate_manifest_endpoint(&url, false) {
                    Ok(()) => ManifestSource::Ready(url),
                    Err(_) => ManifestSource::Invalid,
                },
                Err(_) => ManifestSource::Invalid,
            },
            None => ManifestSource::Missing,
        }
    };
    let loopback = match &source {
        ManifestSource::Ready(url) => net::is_loopback_url(url),
        ManifestSource::Missing | ManifestSource::Invalid => false,
    };
    let has_override = args.state_dir.is_some()
        || args.retry_base_ms != DEFAULT_RETRY_BASE_MS
        || args.close_timeout_ms != DEFAULT_CLOSE_TIMEOUT_MS
        || args.yes
        || args.quiet
        || args.test_loopback;
    if args.test_loopback && !loopback {
        return Err("--test-loopback 仅允许本机 loopback 更新源".to_string());
    }
    if has_override && !loopback {
        return Err("测试参数仅限本机 loopback 更新源使用".to_string());
    }
    Ok(source)
}

fn fail_check(report_path: &Option<PathBuf>, mode: Mode, failure: Failure) -> u8 {
    report::write(
        report_path.as_deref(),
        &json!({"status": "check_failed", "message": failure.message, "code": failure.code}),
    );
    match mode {
        Mode::Manual => 1,
        Mode::Auto => 0,
    }
}

/// Waits for the main program to exit after asking it politely to close. The
/// process handle opened at startup is waited on, so a recycled PID can never
/// be mistaken for the original process. Termination is never forced.
fn close_parent(
    parent: Option<&OwnedHandle>,
    parent_pid: u32,
    timeout_ms: u32,
) -> Result<(), Failure> {
    let Some(handle) = parent else {
        // The process did not exist when the updater started; it is already closed.
        return Ok(());
    };
    if win32::wait_process(handle, 0) {
        return Ok(());
    }
    let _ = win32::request_close(parent_pid);
    if win32::wait_process(handle, timeout_ms) {
        Ok(())
    } else {
        Err(Failure::new(
            "parent_close_timeout",
            "主程序未能在限定时间内退出",
        ))
    }
}

/// Starts the freshly installed main program with no extra arguments. A failed
/// spawn is retried several times before it is reported; the update is already
/// committed at this point, so a failure here never rolls anything back.
fn restart_main(install_dir: &Path) -> bool {
    const ATTEMPTS: u32 = 5;
    for attempt in 0..ATTEMPTS {
        // Null stdio keeps the restarted app from inheriting the updater's own
        // caller pipes or console handles; it is an independent GUI process.
        if Command::new(install_dir.join("WinIsland.exe"))
            .current_dir(install_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return true;
        }
        if attempt + 1 < ATTEMPTS {
            thread::sleep(Duration::from_millis(300 * u64::from(attempt + 1)));
        }
    }
    false
}

/// One complete update attempt: download/verify archive, stage/verify files,
/// ask the main program to close and confirm it exited, then install atomically.
fn attempt_update(
    net: &Net,
    manifest: &Manifest,
    env: &InstallEnv,
    parent: Option<&OwnedHandle>,
    parent_pid: u32,
    close_timeout_ms: u32,
) -> Result<bool, Failure> {
    let paths = download::work_paths(&manifest.archive.sha256_hex);
    download::ensure_verified_archive(net, manifest, &paths)?;
    archive::prepare_staging(&paths.archive, manifest, &paths.staging)?;
    // Only fully verified bytes may cause the main program to close.
    close_parent(parent, parent_pid, close_timeout_ms)?;
    install::install_transaction(env, manifest, &paths.staging)?;

    // From here on the new deployment is committed. Cleanup and restart failures
    // are reported but can never roll the update back.
    download::cleanup_work_root();
    fsutil::remove_our_temps(&env.state_dir);
    fsutil::remove_our_temps(&env.install_dir);
    Ok(restart_main(&env.install_dir))
}

pub fn run(args: UpdateArgs) -> u8 {
    let mode = args.mode;
    let report_path = args.report.as_deref().map(fsutil::absolute);

    let Some(current_version) = Version::parse(&args.current_version) else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("current_version_invalid", "当前版本号无效"),
        );
    };
    let current_text = current_version.to_string();

    let source = match prepare_source(&args) {
        Ok(source) => source,
        Err(message) => {
            write_error(&message);
            return 2;
        }
    };
    if args.parent_pid == std::process::id() {
        write_error("主程序进程号无效");
        return 2;
    }

    let state_dir = state::resolve_state_dir(args.state_dir.as_deref());
    let Ok(exe_path) = std::env::current_exe() else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("install_location_unknown", "无法确定更新器所在目录"),
        );
    };
    let Some(install_dir) = exe_path.parent().map(Path::to_path_buf) else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("install_location_unknown", "无法确定更新器所在目录"),
        );
    };
    let running_exe_name = exe_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let env = InstallEnv {
        state_dir: state_dir.clone(),
        install_dir,
        running_exe_name,
    };

    // One updater per session; a contended invocation touches nothing on disk.
    let _instance = match win32::acquire_instance_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            report::write(report_path.as_deref(), &json!({"status": "busy"}));
            return 0;
        }
        Err(_) => {
            return fail_check(
                &report_path,
                mode,
                Failure::new("instance_lock_failed", "无法初始化更新器"),
            );
        }
    };

    // Local crash recovery always runs before any network access or scheduling.
    match install::recover_pending(&state_dir) {
        Recovery::Failed => {
            return fail_check(
                &report_path,
                mode,
                Failure::new("recovery_failed", "无法恢复上次未完成的更新"),
            );
        }
        Recovery::RolledBack => {
            install::cleanup_startup(&env);
            report::write(
                report_path.as_deref(),
                &json!({"status": "recovered", "message": "已回滚上次未完成的更新"}),
            );
            return 0;
        }
        Recovery::Clean | Recovery::CleanedCommitted => {}
    }
    install::cleanup_startup(&env);

    // Open the main program handle once at startup so PID reuse is impossible.
    let parent: Option<OwnedHandle> = match win32::open_process(args.parent_pid) {
        Ok(handle) => handle,
        Err(()) => {
            return fail_check(
                &report_path,
                mode,
                Failure::new("parent_unavailable", "无法确认主程序状态"),
            );
        }
    };
    let mut state = state::load(&state_dir);
    let now = state::now_unix();

    if mode == Mode::Auto {
        if state.paused {
            report::write(report_path.as_deref(), &json!({"status": "paused"}));
            return 0;
        }
        if let Some(last_check) = state.last_check {
            let due_at = last_check.saturating_add(u64::from(args.interval_days) * 86_400);
            if now < due_at {
                report::write(
                    report_path.as_deref(),
                    &json!({"status": "not_due", "next_check": due_at}),
                );
                return 0;
            }
        }
    } else if state.paused || state.consecutive_failures != 0 {
        // A manual check is the user's explicit retry: it clears the pause and the
        // consecutive failure count before checking anything.
        state.paused = false;
        state.consecutive_failures = 0;
        if state::save(&state_dir, &state).is_err() {
            return fail_check(
                &report_path,
                mode,
                Failure::new("state_write_failed", "无法保存更新状态"),
            );
        }
    }

    let url = match source {
        ManifestSource::Ready(url) => url,
        ManifestSource::Missing => {
            return fail_check(
                &report_path,
                mode,
                Failure::new("manifest_source_missing", "更新源尚未配置"),
            );
        }
        ManifestSource::Invalid => {
            return fail_check(
                &report_path,
                mode,
                Failure::new("manifest_source_invalid", "更新源配置无效"),
            );
        }
    };
    let Ok(net) = Net::new(args.test_loopback) else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("network_init_failed", "无法初始化网络安全连接"),
        );
    };
    let Some(signature_url) = manifest::signature_url(&url) else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("manifest_url_invalid", "更新地址无效"),
        );
    };
    if let Err(failure) = net.validate(&signature_url) {
        return fail_check(&report_path, mode, failure);
    }

    // Fetch the manifest and its detached signature. The signature is verified
    // against the raw downloaded manifest bytes before anything in it is parsed
    // or any URL/version/hash it contains is trusted.
    let manifest_bytes = match net.get_bytes(&url, MAX_MANIFEST_BYTES) {
        Ok(bytes) => bytes,
        Err(failure) => return fail_check(&report_path, mode, failure),
    };
    let signature_bytes = match net.get_bytes(&signature_url, MAX_SIGNATURE_BYTES) {
        Ok(bytes) => bytes,
        Err(failure) => {
            let message = if failure.code == "network_unreachable" {
                "无法连接更新服务器"
            } else {
                "无法获取更新清单签名"
            };
            return fail_check(
                &report_path,
                mode,
                Failure::new("signature_unavailable", message),
            );
        }
    };
    let Ok(signature_text) = std::str::from_utf8(&signature_bytes) else {
        return fail_check(
            &report_path,
            mode,
            Failure::new("signature_invalid", "更新清单签名校验失败"),
        );
    };
    if let Err(failure) = manifest::verify_manifest_signature(&manifest_bytes, signature_text) {
        return fail_check(&report_path, mode, failure);
    }
    let manifest = match Manifest::parse(&manifest_bytes, &url, args.test_loopback) {
        Ok(manifest) => manifest,
        Err(failure) => return fail_check(&report_path, mode, failure),
    };

    // Only a fully verified manifest counts as a successful check. Failed checks
    // never advance last_check, so automatic polling cannot spin on a broken source.
    state.last_check = Some(now);
    if state::save(&state_dir, &state).is_err() {
        return fail_check(
            &report_path,
            mode,
            Failure::new("state_write_failed", "无法保存更新状态"),
        );
    }

    if manifest.version <= current_version {
        report::write(
            report_path.as_deref(),
            &json!({"status": "up_to_date", "current": current_text, "remote": manifest.version_text}),
        );
        return 0;
    }

    // A new version always needs confirmation, in automatic mode too. `--yes`
    // and `--quiet` exist only for loopback verification.
    let accepted = if args.yes {
        true
    } else if args.quiet {
        false
    } else {
        win32::confirm_update(&manifest.version_text)
    };
    if !accepted {
        report::write(
            report_path.as_deref(),
            &json!({"status": "declined", "version": manifest.version_text}),
        );
        return 0;
    }

    let close_timeout_ms = u32::try_from(args.close_timeout_ms).unwrap_or(u32::MAX);
    loop {
        match attempt_update(
            &net,
            &manifest,
            &env,
            parent.as_ref(),
            args.parent_pid,
            close_timeout_ms,
        ) {
            Ok(restart_ok) => {
                state.paused = false;
                state.consecutive_failures = 0;
                state.installed_version = Some(manifest.version_text.clone());
                state.last_check = Some(state::now_unix());
                let state_saved = state::save(&state_dir, &state).is_ok();
                if restart_ok {
                    report::write(
                        report_path.as_deref(),
                        &json!({
                            "status": "updated",
                            "from": current_text,
                            "to": manifest.version_text,
                            "version": manifest.version_text,
                            "state_saved": state_saved
                        }),
                    );
                    return 0;
                }
                // The deployment is committed and stays installed. Tell the user
                // even in automatic mode; only the loopback test switch hides it.
                if !args.quiet {
                    win32::notify_restart_failed();
                }
                report::write(
                    report_path.as_deref(),
                    &json!({
                        "status": "installed_restart_failed",
                        "from": current_text,
                        "to": manifest.version_text,
                        "version": manifest.version_text,
                        "message": win32::RESTART_FAILED_TEXT,
                        "state_saved": state_saved
                    }),
                );
                return 1;
            }
            Err(failure) => {
                state.consecutive_failures = state.consecutive_failures.saturating_add(1);
                if state.consecutive_failures >= MAX_ATTEMPTS {
                    state.paused = true;
                    let _ = state::save(&state_dir, &state);
                    if !args.quiet {
                        win32::notify_update_failed();
                    }
                    report::write(
                        report_path.as_deref(),
                        &json!({
                            "status": "update_failed",
                            "version": manifest.version_text,
                            "message": win32::UPDATE_FAILED_TEXT,
                            "paused": true,
                            "failures": state.consecutive_failures,
                            "code": failure.code
                        }),
                    );
                    return 1;
                }
                let _ = state::save(&state_dir, &state);
                let shift = state.consecutive_failures.saturating_sub(1).min(16);
                let delay = args
                    .retry_base_ms
                    .saturating_mul(1u64 << shift)
                    .min(300_000);
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
            }
        }
    }
}
