// Modified by MOSS-dev-code, 2026-12;
use std::ffi::OsString;
use std::path::PathBuf;

pub const DEFAULT_RETRY_BASE_MS: u64 = 1_000;
pub const DEFAULT_CLOSE_TIMEOUT_MS: u64 = 30_000;
pub const MAX_RETRY_BASE_MS: u64 = 60_000;
pub const MAX_CLOSE_TIMEOUT_MS: u64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Manual,
    Auto,
}

#[derive(Debug, Clone)]
pub struct SignArgs {
    pub manifest: PathBuf,
    pub key_file: PathBuf,
    pub output: PathBuf,
}

#[derive(Debug, Clone)]
pub struct UpdateArgs {
    pub mode: Mode,
    pub interval_days: u32,
    pub parent_pid: u32,
    pub report: Option<PathBuf>,
    pub current_version: String,
    pub manifest_url: Option<String>,
    pub state_dir: Option<PathBuf>,
    pub retry_base_ms: u64,
    pub close_timeout_ms: u64,
    pub yes: bool,
    pub quiet: bool,
    pub test_loopback: bool,
}

#[derive(Debug)]
pub enum Parsed {
    Update(UpdateArgs),
    Sign(SignArgs),
}

fn next_value(raw: &[OsString], index: &mut usize, flag: &str) -> Result<OsString, String> {
    *index += 1;
    raw.get(*index)
        .cloned()
        .ok_or_else(|| format!("参数 {flag} 缺少取值"))
}

fn text_value(value: OsString, flag: &str) -> Result<String, String> {
    value
        .into_string()
        .map_err(|_| format!("参数 {flag} 的取值无效"))
}

fn path_value(value: OsString, flag: &str) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err(format!("参数 {flag} 的取值无效"));
    }
    Ok(PathBuf::from(value))
}

fn number_value(value: OsString, flag: &str) -> Result<u64, String> {
    value
        .to_str()
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(|| format!("参数 {flag} 的取值无效"))
}

fn set_once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("参数 {flag} 重复指定"));
    }
    *slot = Some(value);
    Ok(())
}

pub fn parse(raw: Vec<OsString>) -> Result<Parsed, String> {
    let mut manual = false;
    let mut auto = false;
    let mut sign: Option<PathBuf> = None;
    let mut key_file: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;

    let mut parent_pid: Option<u32> = None;
    let mut interval_days: Option<u32> = None;
    let mut report: Option<PathBuf> = None;
    let mut current_version: Option<String> = None;
    let mut manifest_url: Option<String> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut retry_base_ms: Option<u64> = None;
    let mut close_timeout_ms: Option<u64> = None;
    let mut yes = false;
    let mut quiet = false;
    let mut test_loopback = false;

    let mut index = 0;
    while index < raw.len() {
        let Some(flag) = raw[index].to_str() else {
            return Err("命令行参数无效".to_string());
        };
        match flag {
            "--manual" => manual = true,
            "--auto" => auto = true,
            "--sign" => {
                let value = path_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut sign, value, flag)?;
            }
            "--key-file" => {
                let value = path_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut key_file, value, flag)?;
            }
            "--output" => {
                let value = path_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut output, value, flag)?;
            }
            "--parent-pid" => {
                let value = number_value(next_value(&raw, &mut index, flag)?, flag)?;
                let pid = u32::try_from(value).map_err(|_| "主程序进程号无效".to_string())?;
                if pid == 0 {
                    return Err("主程序进程号无效".to_string());
                }
                set_once(&mut parent_pid, pid, flag)?;
            }
            "--interval-days" => {
                let value = number_value(next_value(&raw, &mut index, flag)?, flag)?;
                if !(1..=7).contains(&value) {
                    return Err("自动检查间隔必须为 1 到 7 天".to_string());
                }
                let days =
                    u32::try_from(value).map_err(|_| "自动检查间隔必须为 1 到 7 天".to_string())?;
                set_once(&mut interval_days, days, flag)?;
            }
            "--report" => {
                let value = path_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut report, value, flag)?;
            }
            "--current-version" => {
                let value = text_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut current_version, value, flag)?;
            }
            "--manifest-url" => {
                let value = text_value(next_value(&raw, &mut index, flag)?, flag)?;
                if value.is_empty() {
                    return Err("参数 --manifest-url 的取值无效".to_string());
                }
                set_once(&mut manifest_url, value, flag)?;
            }
            "--state-dir" => {
                let value = path_value(next_value(&raw, &mut index, flag)?, flag)?;
                set_once(&mut state_dir, value, flag)?;
            }
            "--retry-base-ms" => {
                let value = number_value(next_value(&raw, &mut index, flag)?, flag)?;
                if value > MAX_RETRY_BASE_MS {
                    return Err("重试等待时间超出允许范围".to_string());
                }
                set_once(&mut retry_base_ms, value, flag)?;
            }
            "--close-timeout-ms" => {
                let value = number_value(next_value(&raw, &mut index, flag)?, flag)?;
                if value == 0 || value > MAX_CLOSE_TIMEOUT_MS {
                    return Err("关闭等待时间超出允许范围".to_string());
                }
                set_once(&mut close_timeout_ms, value, flag)?;
            }
            "--yes" => yes = true,
            "--quiet" => quiet = true,
            "--test-loopback" => test_loopback = true,
            _ => return Err("存在未知的命令行参数".to_string()),
        }
        index += 1;
    }

    if let Some(manifest) = sign {
        let update_flag_used = manual
            || auto
            || parent_pid.is_some()
            || interval_days.is_some()
            || report.is_some()
            || current_version.is_some()
            || manifest_url.is_some()
            || state_dir.is_some()
            || retry_base_ms.is_some()
            || close_timeout_ms.is_some()
            || yes
            || quiet
            || test_loopback;
        if update_flag_used {
            return Err("--sign 不能与更新参数同时使用".to_string());
        }
        let Some(key_file) = key_file else {
            return Err("--sign 需要同时指定 --key-file 和 --output".to_string());
        };
        let Some(output) = output else {
            return Err("--sign 需要同时指定 --key-file 和 --output".to_string());
        };
        return Ok(Parsed::Sign(SignArgs {
            manifest,
            key_file,
            output,
        }));
    }
    if key_file.is_some() || output.is_some() {
        return Err("--key-file 和 --output 只能与 --sign 一起使用".to_string());
    }

    let mode = match (manual, auto) {
        (true, false) => Mode::Manual,
        (false, true) => Mode::Auto,
        _ => return Err("必须且只能指定 --manual 或 --auto".to_string()),
    };
    let Some(parent_pid) = parent_pid else {
        return Err("缺少 --parent-pid".to_string());
    };
    if mode == Mode::Auto && interval_days.is_none() {
        return Err("自动模式需要 --interval-days（1 到 7）".to_string());
    }

    Ok(Parsed::Update(UpdateArgs {
        mode,
        interval_days: interval_days.unwrap_or(7),
        parent_pid,
        report,
        current_version: current_version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
        manifest_url,
        state_dir,
        retry_base_ms: retry_base_ms.unwrap_or(DEFAULT_RETRY_BASE_MS),
        close_timeout_ms: close_timeout_ms.unwrap_or(DEFAULT_CLOSE_TIMEOUT_MS),
        yes,
        quiet,
        test_loopback,
    }))
}
