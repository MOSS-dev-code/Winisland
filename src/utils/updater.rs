// Modified by MOSS-dev-code, 2026-12;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use winisland_core::i18n::tr;

const UPDATER_EXECUTABLE: &str = "WinIslandUpdater.exe";
const UPDATE_POLL_SECS: u64 = 60;
/// Prevents the main process from starting overlapping checks. The updater owns the
/// machine-wide lock that protects downloads and installation.
static UPDATE_HELPER_ACTIVE: AtomicBool = AtomicBool::new(false);

struct HelperGuard;

impl HelperGuard {
    fn acquire() -> Option<Self> {
        UPDATE_HELPER_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(Self)
    }
}

impl Drop for HelperGuard {
    fn drop(&mut self) {
        UPDATE_HELPER_ACTIVE.store(false, Ordering::Release);
    }
}

#[derive(Deserialize)]
struct UpdateReport {
    status: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    remote: Option<String>,
}

pub fn get_app_dir() -> PathBuf {
    let path = crate::platform::shell().data_dir();
    if !path.exists() {
        let _ = std::fs::create_dir_all(&path);
    }
    path
}

fn helper_path() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable
        .parent()
        .ok_or_else(|| "the application directory is unavailable".to_string())?;
    let helper = directory.join(UPDATER_EXECUTABLE);
    helper
        .is_file()
        .then_some(helper)
        .ok_or_else(|| tr("update_helper_missing"))
}

fn command(helper: &Path) -> Command {
    let mut command = Command::new(helper);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn report_path() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    get_app_dir()
        .join("updates")
        .join(format!("report-{}-{stamp}.json", std::process::id()))
}

fn read_report(path: &Path) -> Option<UpdateReport> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn start_update_checker() {
    tokio::spawn(async move {
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(Duration::from_secs(UPDATE_POLL_SECS)).await;
            }
            first = false;
            let config = crate::core::persistence::load_config();
            if !config.check_for_updates {
                continue;
            }
            let days = config.update_check_interval.round().clamp(1.0, 7.0) as u32;
            let Some(guard) = HelperGuard::acquire() else {
                continue;
            };
            let spawned = std::thread::Builder::new()
                .name("winisland-update-check".to_string())
                .spawn(move || {
                    let _guard = guard;
                    run_automatic_check(days);
                });
            if let Err(error) = spawned {
                log::warn!("Update scheduler could not start a helper: {error}");
            }
        }
    });
}

fn run_automatic_check(days: u32) {
    let helper = match helper_path() {
        Ok(helper) => helper,
        Err(error) => {
            log::warn!("Update scheduler: {error}");
            return;
        }
    };
    let status = command(&helper)
        .arg("--auto")
        .arg("--parent-pid")
        .arg(std::process::id().to_string())
        .arg("--interval-days")
        .arg(days.to_string())
        .arg("--current-version")
        .arg(env!("CARGO_PKG_VERSION"))
        .status();
    match status {
        Ok(status) => log::info!("Update helper (automatic) exited with {status}"),
        Err(error) => log::warn!("Cannot start {UPDATER_EXECUTABLE}: {error}"),
    }
}

pub fn check_updates_manually() {
    let Some(guard) = HelperGuard::acquire() else {
        std::thread::spawn(|| {
            crate::platform::shell()
                .information_dialog(&tr("update_no_update_title"), &tr("update_helper_busy"));
        });
        return;
    };
    std::thread::spawn(move || {
        let _guard = guard;
        run_manual_check();
    });
}

fn run_manual_check() {
    let helper = match helper_path() {
        Ok(helper) => helper,
        Err(message) => {
            show_information(tr("update_no_update_title"), message);
            return;
        }
    };
    let report_path = report_path();
    if let Some(directory) = report_path.parent()
        && let Err(error) = std::fs::create_dir_all(directory)
    {
        log::warn!("Cannot create the update report directory: {error}");
    }
    let status = command(&helper)
        .arg("--manual")
        .arg("--parent-pid")
        .arg(std::process::id().to_string())
        .arg("--current-version")
        .arg(env!("CARGO_PKG_VERSION"))
        .arg("--report")
        .arg(&report_path)
        .status();
    let report = read_report(&report_path);
    let _ = std::fs::remove_file(&report_path);
    handle_manual_result(status, report);
}

fn handle_manual_result(status: Result<ExitStatus, std::io::Error>, report: Option<UpdateReport>) {
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            log::warn!("Cannot start {UPDATER_EXECUTABLE}: {error}");
            show_information(tr("update_no_update_title"), tr("update_helper_missing"));
            return;
        }
    };
    let Some(report) = report else {
        if !status.success() {
            show_information(
                tr("update_no_update_title"),
                tr_args("update_check_failed_detail", "更新程序异常退出"),
            );
        }
        log::info!("Update helper exited without a report: {status}");
        return;
    };
    match report.status.as_str() {
        "up_to_date" => {
            log::info!(
                "Update check: current is {} and remote is {}",
                report.current.as_deref().unwrap_or("?"),
                report.remote.as_deref().unwrap_or("?")
            );
            show_information(tr("update_no_update_title"), tr("update_no_update_desc"));
        }
        "check_failed" => {
            let detail = report
                .message
                .filter(|message| !message.trim().is_empty())
                .unwrap_or_else(|| tr("update_failed_desc"));
            log::warn!("Update check failed: {detail}");
            show_information(
                tr("update_no_update_title"),
                tr_args("update_check_failed_detail", &detail),
            );
        }
        "declined" => log::info!("The user postponed the available update"),
        "busy" => show_information(tr("update_no_update_title"), tr("update_helper_busy")),
        "recovered" => {
            let body = report.message.unwrap_or_else(|| tr("update_recovered"));
            show_information(tr("update_no_update_title"), body);
        }
        "update_failed" | "paused" | "failed" => {
            // The update helper already showed the installation failure and pause notice.
            log::warn!("The update helper paused after repeated installation failures");
        }
        "installed_restart_failed" => {
            let detail = report
                .message
                .unwrap_or_else(|| tr("update_restart_failed"));
            show_information(tr("update_no_update_title"), detail);
        }
        "updated" => {
            log::info!("The update helper installed the new version and restarted WinIsland")
        }
        other => {
            log::warn!("Update helper returned an unexpected status: {other}");
            if !status.success() {
                show_information(
                    tr("update_no_update_title"),
                    tr_args("update_check_failed_detail", other),
                );
            }
        }
    }
}

fn tr_args(key: &str, value: &str) -> String {
    winisland_core::i18n::tr_args(key, &[value])
}

fn show_information(title: String, body: String) {
    crate::platform::shell().information_dialog(&title, &body);
}
