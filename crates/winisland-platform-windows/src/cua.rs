// Modified by MOSS-dev-code, 2026-12;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use windows::Win32::System::SystemInformation::{IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64};
use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
use winisland_platform::ComputerUse;

use crate::capture::interop::windows_build;
use crate::cua_animator;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CONNECT_TIMEOUT_MS: &str = "60000";
const GRACE_MS: &str = "3000";
const ANIMATION_OWNER: &str = "winisland";
const ANIMATION_POINT_TIMEOUT_MS: u64 = 10_000;
const ACTIVITY_WINDOW_MS: u64 = 30_000;
const MIN_WINDOWS_BUILD: u32 = 22_000;

#[derive(Debug)]
pub(crate) struct CuaError {
    code: &'static str,
    message: String,
}

impl CuaError {
    fn local(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CuaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

pub struct WindowsComputerUse;

impl ComputerUse for WindowsComputerUse {
    fn request(&self, method: &str, params: &str) -> Result<String, String> {
        let params: Value = serde_json::from_str(params)
            .map_err(|error| format!("CUA_INVALID_ARGUMENT: invalid parameters: {error}"))?;
        let mouse_operation = matches!(
            method,
            "click" | "mouseMove" | "toggleMouse" | "drag" | "scroll"
        );
        if method == "scroll"
            || (mouse_operation
                && params
                    .get("useSystemInput")
                    .and_then(Value::as_bool)
                    .is_some_and(|value| value))
        {
            return Err(
                "CUA_UNSUPPORTED: real system mouse input is unavailable; use background mouse input or UI Automation. System keyboard input remains available for keyboard actions."
                    .into(),
            );
        }
        let value = request(method, params).map_err(|error| error.to_string())?;
        serde_json::to_string(&value)
            .map_err(|error| format!("CUA_PROTOCOL: cannot encode result: {error}"))
    }

    fn set_animations_enabled(&self, enabled: bool) {
        configure_animations(enabled);
    }

    fn clear_animations(&self) {
        clear_feedback_animations();
    }

    fn take_window_activity(&self) -> Result<String, String> {
        let value = take_window_activity().map_err(|error| error.to_string())?;
        serde_json::to_string(&value)
            .map_err(|error| format!("CUA_PROTOCOL: cannot encode activity: {error}"))
    }
}

fn client() -> &'static Mutex<Cua> {
    static CLIENT: OnceLock<Mutex<Cua>> = OnceLock::new();
    CLIENT.get_or_init(|| Mutex::new(Cua::default()))
}

fn request(method: &str, params: Value) -> Result<Value, CuaError> {
    let mut client = client()
        .lock()
        .map_err(|_| CuaError::local("CUA_STATE", "Computer Use state is unavailable"))?;
    client.request(method, params)
}

pub(crate) fn configure_animations(enabled: bool) {
    cua_animator::set_reduced_motion(!enabled);
}

pub(crate) fn clear_feedback_animations() {
    cua_animator::clear(ANIMATION_OWNER);
}

fn take_window_activity() -> Result<Value, CuaError> {
    let mut client = client()
        .lock()
        .map_err(|_| CuaError::local("CUA_STATE", "Computer Use state is unavailable"))?;
    client.take_activity()
}

fn ensure_supported() -> Result<(), CuaError> {
    let mut process_machine = IMAGE_FILE_MACHINE::default();
    let mut native_machine = IMAGE_FILE_MACHINE::default();
    // SAFETY: GetCurrentProcess returns the process pseudo-handle, and both output pointers are valid.
    unsafe {
        IsWow64Process2(
            GetCurrentProcess(),
            &mut process_machine,
            Some(&mut native_machine),
        )
    }
    .map_err(|error| {
        CuaError::local(
            "CUA_UNSUPPORTED",
            format!("cannot determine the native Windows architecture: {error}"),
        )
    })?;
    if native_machine != IMAGE_FILE_MACHINE_AMD64 {
        return Err(CuaError::local(
            "CUA_UNSUPPORTED",
            "Computer Use requires Windows 11 x64; it is unavailable on this system",
        ));
    }
    let build = windows_build().map_err(|error| {
        CuaError::local(
            "CUA_UNSUPPORTED",
            format!("cannot determine the Windows build: {error}"),
        )
    })?;
    if build < MIN_WINDOWS_BUILD {
        return Err(CuaError::local(
            "CUA_UNSUPPORTED",
            format!(
                "Computer Use requires Windows 11 x64 (build {MIN_WINDOWS_BUILD} or later); this system is build {build}"
            ),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Cua {
    connection: Option<Connection>,
    activity_reader: Option<Connection>,
    activity_read_key: Option<String>,
    next_id: u64,
}

impl Cua {
    fn request(&mut self, method: &str, params: Value) -> Result<Value, CuaError> {
        ensure_supported()?;
        if self.connection.is_none() {
            let read_key = activity_read_key();
            self.connection = Some(Connection::start(
                Some(ACTIVITY_WINDOW_MS),
                Some(&read_key),
            )?);
            self.activity_read_key = Some(read_key);
            self.activity_reader = None;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = format!("{:016x}", self.next_id);
        let result = match self.connection.as_mut() {
            Some(connection) => connection.request(&id, method, params),
            None => Err(CuaError::local(
                "CUA_STATE",
                "Computer Use connection is unavailable",
            )),
        };
        if result.as_ref().is_err_and(|error| {
            matches!(
                error.code,
                "CUA_BROKEN" | "CUA_PROTOCOL" | "CUA_TIMEOUT" | "CUA_BUSY"
            )
        }) {
            // A lost pipe invalidates every application handle on that connection.
            self.connection = None;
            self.activity_reader = None;
            self.activity_read_key = None;
        }
        result
    }

    fn take_activity(&mut self) -> Result<Value, CuaError> {
        let Some(read_key) = self.activity_read_key.clone() else {
            return Ok(Value::Array(Vec::new()));
        };
        if self.activity_reader.is_none() {
            self.activity_reader = Some(Connection::start(None, None)?);
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = format!("{:016x}", self.next_id);
        let result = match self.activity_reader.as_mut() {
            Some(reader) => reader.request(&id, "takeWindowActivity", json!({"readKey": read_key})),
            None => Err(CuaError::local(
                "CUA_STATE",
                "Computer Use activity reader is unavailable",
            )),
        };
        if result.as_ref().is_err_and(|error| {
            matches!(
                error.code,
                "CUA_BROKEN" | "CUA_PROTOCOL" | "CUA_TIMEOUT" | "CUA_BUSY"
            )
        }) {
            self.activity_reader = None;
        }
        result
    }
}

struct Connection {
    child: Child,
    stdin: Option<ChildStdin>,
    _readiness: BufReader<ChildStdout>,
    reader: BufReader<File>,
    writer: File,
}

struct Handshake {
    stdin: Option<ChildStdin>,
    readiness: BufReader<ChildStdout>,
    reader: BufReader<File>,
    writer: File,
}

impl Connection {
    fn start(
        recent_activity_window_ms: Option<u64>,
        activity_read_key: Option<&str>,
    ) -> Result<Self, CuaError> {
        let helper = helper_path()?;
        let runtime_key = sha256_file(&helper)?;
        let instance_id = instance_id();
        let mut command = Command::new(&helper);
        command
            .current_dir(helper.parent().unwrap_or_else(|| std::path::Path::new(".")))
            .arg("--serve")
            .arg("--instance-id")
            .arg(&instance_id)
            .arg("--runtime-key")
            .arg(&runtime_key)
            .arg("--connect-timeout-ms")
            .arg(CONNECT_TIMEOUT_MS)
            .arg("--grace-ms")
            .arg(GRACE_MS)
            .arg("--host-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|error| {
            CuaError::local(
                "CUA_START",
                format!("cannot start the Computer Use helper: {error}"),
            )
        })?;
        match handshake(
            &mut child,
            &runtime_key,
            &instance_id,
            recent_activity_window_ms,
            activity_read_key,
        ) {
            Ok(handshake) => Ok(Self {
                child,
                stdin: handshake.stdin,
                _readiness: handshake.readiness,
                reader: handshake.reader,
                writer: handshake.writer,
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn request(&mut self, id: &str, method: &str, params: Value) -> Result<Value, CuaError> {
        let window_id = params
            .get("windowId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let prepare = matches!(
            method,
            "click"
                | "mouseMove"
                | "toggleMouse"
                | "drag"
                | "scroll"
                | "invoke"
                | "setValue"
                | "selectText"
                | "performAction"
        );
        let frame = if prepare {
            json!({"id": id, "method": method, "params": params, "prepare": true})
        } else {
            json!({"id": id, "method": method, "params": params})
        };
        let mut bytes = serde_json::to_vec(&frame)
            .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
        bytes.push(b'\n');
        self.writer
            .write_all(&bytes)
            .and_then(|()| self.writer.flush())
            .map_err(|error| {
                CuaError::local(
                    "CUA_BROKEN",
                    format!("cannot write to the Computer Use helper: {error}"),
                )
            })?;
        let mut line = String::new();
        loop {
            line.clear();
            let read = self.reader.read_line(&mut line).map_err(|error| {
                CuaError::local(
                    "CUA_BROKEN",
                    format!("cannot read from the Computer Use helper: {error}"),
                )
            })?;
            if read == 0 {
                return Err(CuaError::local(
                    "CUA_BROKEN",
                    "the Computer Use helper closed the connection",
                ));
            }
            let reply: Value = serde_json::from_str(line.trim_end())
                .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
            if reply.get("type").and_then(Value::as_str) == Some("diagnostic") {
                continue;
            }
            if reply.get("type").and_then(Value::as_str) == Some("prepare") {
                if reply.get("requestId").and_then(Value::as_str) != Some(id) {
                    continue;
                }
                if let (Some(window), Some(pointer)) = (
                    window_id.as_deref(),
                    reply.get("pointer").filter(|pointer| pointer.is_object()),
                ) {
                    cua_animator::point(
                        ANIMATION_OWNER,
                        window,
                        pointer,
                        ANIMATION_POINT_TIMEOUT_MS,
                    );
                }
                if reply.get("wait").and_then(Value::as_bool) == Some(true) {
                    let control = json!({"type": "dispatch", "id": id});
                    let mut bytes = serde_json::to_vec(&control)
                        .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
                    bytes.push(b'\n');
                    self.writer
                        .write_all(&bytes)
                        .and_then(|()| self.writer.flush())
                        .map_err(|error| {
                            CuaError::local(
                                "CUA_BROKEN",
                                format!("cannot dispatch the Computer Use operation: {error}"),
                            )
                        })?;
                }
                continue;
            }
            if reply.get("id").and_then(Value::as_str) != Some(id) {
                continue;
            }
            if let Some(error) = reply.get("error") {
                let code = error
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("CUA_ERROR");
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the Computer Use helper rejected the operation");
                return Err(CuaError::local(
                    match code {
                        "NATIVE_TIMEOUT" => "CUA_TIMEOUT",
                        "NATIVE_BUSY" => "CUA_BUSY",
                        "NATIVE_CLEANUP" | "NATIVE_EXITED" | "NATIVE_IO" => "CUA_BROKEN",
                        _ => "CUA_ERROR",
                    },
                    format!("{code}: {message}"),
                ));
            }
            let result = reply
                .get("result")
                .cloned()
                .ok_or_else(|| CuaError::local("CUA_PROTOCOL", "helper reply has no result"))?;
            let settle_window = window_id
                .as_deref()
                .or_else(|| result.get("windowId").and_then(Value::as_str));
            if let Some(window) = settle_window {
                cua_animator::settle(ANIMATION_OWNER, window);
            }
            return Ok(result);
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.writer.write_all(b"{\"type\":\"close\"}\n");
        let _ = self.writer.flush();
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn handshake(
    child: &mut Child,
    runtime_key: &str,
    instance_id: &str,
    recent_activity_window_ms: Option<u64>,
    activity_read_key: Option<&str>,
) -> Result<Handshake, CuaError> {
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or_else(|| {
        CuaError::local("CUA_START", "the Computer Use helper has no control output")
    })?;
    let mut readiness = BufReader::new(stdout);
    let mut line = String::new();
    let read = readiness.read_line(&mut line).map_err(|error| {
        CuaError::local(
            "CUA_START",
            format!("cannot read helper readiness: {error}"),
        )
    })?;
    if read == 0 {
        return Err(CuaError::local(
            "CUA_START",
            "the Computer Use helper exited before becoming ready",
        ));
    }
    let ready: Value = serde_json::from_str(line.trim_end())
        .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
    if ready.get("type").and_then(Value::as_str) != Some("ready") {
        return Err(CuaError::local(
            "CUA_PROTOCOL",
            "the Computer Use helper returned an unexpected readiness message",
        ));
    }
    if ready.get("runtimeKey").and_then(Value::as_str) != Some(runtime_key)
        || ready.get("launcherId").and_then(Value::as_str) != Some(instance_id)
    {
        return Err(CuaError::local(
            "CUA_PROTOCOL",
            "the Computer Use helper readiness does not match this instance",
        ));
    }
    let service_instance = ready
        .get("instanceId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CuaError::local(
                "CUA_PROTOCOL",
                "the Computer Use helper did not report a service instance",
            )
        })?;
    let endpoint = ready
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CuaError::local(
                "CUA_PROTOCOL",
                "the Computer Use helper did not report an endpoint",
            )
        })?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint)
        .map_err(|error| {
            CuaError::local(
                "CUA_START",
                format!("cannot connect to the Computer Use helper: {error}"),
            )
        })?;
    let writer = file.try_clone().map_err(|error| {
        CuaError::local(
            "CUA_START",
            format!("cannot open the helper output: {error}"),
        )
    })?;
    let mut reader = BufReader::new(file);
    let mut config = json!({
        "maxRequestBytes": 1_048_576_u64,
        "maxResponseBytes": 33_554_432_u64,
        "axTimeoutMs": 5_000_u64,
        // Background typing posts ordered window messages; the old 0.5 ms
        // per-character timer added latency without making delivery reliable.
        "textEventIntervalMs": 0.0,
        "screenshotTimeoutMs": 5_000_u64,
        "timeoutMs": 30_000_u64,
        "graceMs": 3_000_u64,
        "pollIntervalMs": 10_u64,
        "maxClickHoldMs": 5_000_u64,
        "maxDiffNotifications": 50_u64,
        "recentActivityWindowMs": recent_activity_window_ms
            .map_or_else(|| json!("off"), |milliseconds| json!(milliseconds)),
        "inputGap": {
            "show": "off",
            // The helper always applies its third policy to background typing
            // and clipboard paste even though they target one window. Keep
            // activation's foreground-change guard short and make that
            // background-only policy effectively immediate.
            "activate": {"quietForMs": 100_u64, "maxWaitMs": 500_u64, "events": "keyboard"},
            "useSystemInput": {"quietForMs": 1_u64, "maxWaitMs": 1_u64, "events": "all"},
        },
    });
    if let Some(read_key) = activity_read_key {
        config["activityReadKey"] = json!(read_key);
    }
    let hello = json!({
        "type": "hello",
        "protocol": 1,
        "runtimeKey": runtime_key,
        "config": config,
    });
    let mut hello_bytes = serde_json::to_vec(&hello)
        .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
    hello_bytes.push(b'\n');
    // The writer was cloned from the same pipe handle; send hello before reading.
    write_hello(&writer, &hello_bytes)?;
    let mut accepted_line = String::new();
    let read = reader.read_line(&mut accepted_line).map_err(|error| {
        CuaError::local(
            "CUA_START",
            format!("cannot read the helper handshake: {error}"),
        )
    })?;
    if read == 0 {
        return Err(CuaError::local(
            "CUA_START",
            "the Computer Use helper closed during the handshake",
        ));
    }
    let accepted: Value = serde_json::from_str(accepted_line.trim_end())
        .map_err(|error| CuaError::local("CUA_PROTOCOL", error.to_string()))?;
    if accepted.get("type").and_then(Value::as_str) != Some("ready")
        || accepted.get("runtimeKey").and_then(Value::as_str) != Some(runtime_key)
        || accepted.get("instanceId").and_then(Value::as_str) != Some(service_instance)
    {
        return Err(CuaError::local(
            "CUA_PROTOCOL",
            "the Computer Use helper rejected the handshake",
        ));
    }
    Ok(Handshake {
        stdin,
        readiness,
        reader,
        writer,
    })
}

fn write_hello(mut writer: &File, bytes: &[u8]) -> Result<(), CuaError> {
    writer
        .write_all(bytes)
        .and_then(|()| writer.flush())
        .map_err(|error| {
            CuaError::local(
                "CUA_START",
                format!("cannot send the helper handshake: {error}"),
            )
        })
}

fn helper_path() -> Result<PathBuf, CuaError> {
    let executable = std::env::current_exe().map_err(|error| {
        CuaError::local(
            "CUA_START",
            format!("cannot locate the WinIsland executable: {error}"),
        )
    })?;
    let Some(directory) = executable.parent() else {
        return Err(CuaError::local(
            "CUA_START",
            "the WinIsland executable has no directory",
        ));
    };
    let path = directory
        .join("cua")
        .join("win-x64")
        .join("dsh-cua-windows.exe");
    if path.is_file() {
        return Ok(path);
    }
    Err(CuaError::local(
        "CUA_MISSING",
        format!(
            "the Computer Use helper is not installed at {}",
            path.display()
        ),
    ))
}

fn sha256_file(path: &PathBuf) -> Result<String, CuaError> {
    let bytes = std::fs::read(path).map_err(|error| {
        CuaError::local(
            "CUA_START",
            format!("cannot read the Computer Use helper: {error}"),
        )
    })?;
    let digest = Sha256::digest(&bytes);
    let mut hash = String::with_capacity(64);
    for byte in digest {
        hash.push_str(&format!("{byte:02x}"));
    }
    Ok(hash)
}

fn instance_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as u64);
    let pid = u64::from(std::process::id());
    let counter = {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    };
    format!("{nanos:016x}{:016x}", (pid << 32) ^ counter)
}

fn activity_read_key() -> String {
    let id = instance_id();
    format!(
        "{}-{}-{}-{}-{}",
        &id[0..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..32]
    )
}
