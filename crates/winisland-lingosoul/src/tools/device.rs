// Modified by MOSS-dev-code, 2026-12;

use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

const OUTPUT_LIMIT: u64 = 64 * 1024;
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const SET_TIMEOUT: Duration = Duration::from_secs(30);

/// Windows PowerShell 5.1 projects WinRT types but has no await, so the scripts wait on each
/// IAsyncOperation through the WinRT AsTask extension. Radio changes are only reported after
/// reading the state back: an allowed request can still be overridden by hardware or policy.
const PREAMBLE: &str = r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}
$null = [Windows.Devices.Radios.Radio,Windows.Devices.Radios,ContentType=WindowsRuntime]
$null = [Windows.Devices.Radios.RadioState,Windows.Devices.Radios,ContentType=WindowsRuntime]
$null = [Windows.Devices.Radios.RadioAccessStatus,Windows.Devices.Radios,ContentType=WindowsRuntime]
"#;

const STATUS_SCRIPT: &str = r#"try {
    $radios = Await ([Windows.Devices.Radios.Radio]::GetRadiosAsync()) ([System.Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]])
    $items = @()
    foreach ($radio in $radios) {
        $items += [pscustomobject]@{
            kind = $radio.Kind.ToString().ToLowerInvariant()
            name = [string]$radio.Name
            state = $radio.State.ToString().ToLowerInvariant()
        }
    }
    $payload = [pscustomobject]@{ ok = $true; radios = @($items) }
} catch {
    $payload = [pscustomobject]@{ ok = $false; error = $_.Exception.Message }
}
$payload | ConvertTo-Json -Depth 5 -Compress
"#;

/// `__KINDS__` and `__DESIRED__` are replaced only with values from a closed set, so model
/// arguments never reach the script text. A radio that is already in the requested state is
/// not asked to change; it is still read back and reported.
const SET_SCRIPT: &str = r#"try {
    $kinds = @(__KINDS__)
    $desiredName = '__DESIRED__'
    $desired = if ($desiredName -eq 'on') { [Windows.Devices.Radios.RadioState]::On } else { [Windows.Devices.Radios.RadioState]::Off }
    $radios = Await ([Windows.Devices.Radios.Radio]::GetRadiosAsync()) ([System.Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]])
    $results = @()
    foreach ($radio in $radios) {
        $kind = $radio.Kind.ToString().ToLowerInvariant()
        if ($kinds -notcontains $kind) { continue }
        $before = $radio.State.ToString().ToLowerInvariant()
        $access = 'not_requested'
        $changed = $false
        if ($before -ne $desiredName -and $before -ne 'disabled') {
            $changed = $true
            try {
                $access = (Await ($radio.SetStateAsync($desired)) ([Windows.Devices.Radios.RadioAccessStatus])).ToString().ToLowerInvariant()
            } catch {
                $access = 'error: ' + $_.Exception.Message
            }
        }
        $after = $radio.State.ToString().ToLowerInvariant()
        if ($changed -and $access -eq 'allowed' -and $after -ne $desiredName) {
            for ($i = 0; $i -lt 24; $i++) {
                Start-Sleep -Milliseconds 250
                $after = $radio.State.ToString().ToLowerInvariant()
                if ($after -eq $desiredName) { break }
            }
        }
        $results += [pscustomobject]@{
            kind = $kind
            name = [string]$radio.Name
            before = $before
            after = $after
            requested = $desiredName
            changed = $changed
            access_status = $access
            confirmed = ($after -eq $desiredName)
        }
    }
    $payload = [pscustomobject]@{ ok = $true; results = @($results) }
} catch {
    $payload = [pscustomobject]@{ ok = $false; error = $_.Exception.Message }
}
$payload | ConvertTo-Json -Depth 5 -Compress
"#;

#[derive(Clone, Copy)]
enum Target {
    Bluetooth,
    Wifi,
    AirplaneMode,
}

impl Target {
    fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "bluetooth" => Ok(Self::Bluetooth),
            "wifi" | "wi-fi" | "wlan" => Ok(Self::Wifi),
            "airplane_mode" | "airplane-mode" | "airplane" => Ok(Self::AirplaneMode),
            _ => Err("target must be bluetooth, wifi or airplane_mode".into()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Bluetooth => "bluetooth",
            Self::Wifi => "wifi",
            Self::AirplaneMode => "airplane_mode",
        }
    }

    fn radio_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Bluetooth => &["bluetooth"],
            Self::Wifi => &["wifi"],
            Self::AirplaneMode => &["wifi", "bluetooth", "mobilebroadband"],
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Bluetooth => "Bluetooth",
            Self::Wifi => "Wi-Fi",
            Self::AirplaneMode => "wireless",
        }
    }
}

pub(super) async fn status(cancel: &CancellationToken) -> Result<Value, String> {
    let script = format!("{PREAMBLE}\n{STATUS_SCRIPT}");
    let payload = run(&script, STATUS_TIMEOUT, cancel).await?;
    let radios = array(payload.get("radios"));
    if radios.is_empty() {
        return Ok(json!({
            "radios": radios,
            "note": "Windows did not report any wireless radios on this computer.",
        }));
    }
    Ok(json!({ "radios": radios }))
}

pub(super) async fn set(args: &Value, cancel: &CancellationToken) -> Result<Value, String> {
    let target = Target::parse(super::required_text(args, "target")?)?;
    let enabled = args
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or("enabled must be true or false")?;
    let kinds = target
        .radio_kinds()
        .iter()
        .map(|kind| format!("'{kind}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let desired = if enabled { "on" } else { "off" };
    let script = format!(
        "{PREAMBLE}\n{}",
        SET_SCRIPT
            .replace("__KINDS__", &kinds)
            .replace("__DESIRED__", desired)
    );
    let payload = run(&script, SET_TIMEOUT, cancel).await?;
    let results = array(payload.get("results"));
    if results.is_empty() {
        return Err(format!(
            "No {} radio was found on this computer.",
            target.description()
        ));
    }
    let confirmed = results
        .iter()
        .all(|radio| radio.get("confirmed").and_then(Value::as_bool) == Some(true));
    if !confirmed {
        let details = results
            .iter()
            .filter(|radio| radio.get("confirmed").and_then(Value::as_bool) != Some(true))
            .map(failure_detail)
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!(
            "Windows did not confirm the {} radio change to {desired}. {details}",
            target.description()
        ));
    }
    let changed = results
        .iter()
        .any(|radio| radio.get("changed").and_then(Value::as_bool) == Some(true));
    Ok(json!({
        "target": target.name(),
        "requested": desired,
        "confirmed": true,
        "changed": changed,
        "radios": results,
    }))
}

fn failure_detail(radio: &Value) -> String {
    let kind = radio.get("kind").and_then(Value::as_str).unwrap_or("radio");
    let name = radio.get("name").and_then(Value::as_str).unwrap_or(kind);
    let before = radio
        .get("before")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let after = radio
        .get("after")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let requested = radio
        .get("requested")
        .and_then(Value::as_str)
        .unwrap_or("the requested state");
    match radio
        .get("access_status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
    {
        "not_requested" => format!(
            "{name} ({kind}) is {after} and apps cannot switch it to {requested}; it may be disabled by the system."
        ),
        "allowed" => format!(
            "{name} ({kind}) stayed {after} after Windows accepted the request to switch it to {requested}; a hardware switch or policy may be overriding the change."
        ),
        "deniedbyuser" => format!(
            "{name} ({kind}) stayed {after}; Windows denied app access to radios (DeniedByUser)."
        ),
        "deniedbysystem" => format!(
            "{name} ({kind}) stayed {after}; Windows denied the change by system policy (DeniedBySystem)."
        ),
        "unspecified" => format!(
            "{name} ({kind}) stayed {after} (was {before}); Windows did not allow the change (Unspecified)."
        ),
        access if access.starts_with("error") => format!(
            "{name} ({kind}) stayed {after} (was {before}); Windows returned an error while switching it: {access}."
        ),
        access => format!(
            "{name} ({kind}) stayed {after} (was {before}); Windows reported radio access '{access}'."
        ),
    }
}

fn array(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(_)) => value.cloned().into_iter().collect(),
        _ => Vec::new(),
    }
}

async fn read_limited(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    stream
        .take(OUTPUT_LIMIT)
        .read_to_end(&mut output)
        .await
        .map_err(|error| format!("Cannot read the Windows radio helper output: {error}"))?;
    Ok(output)
}

fn parse_output(exit_code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(stdout);
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let payload = match serde_json::from_str::<Value>(line) {
        Ok(payload) => payload,
        Err(_) => {
            let errors = String::from_utf8_lossy(stderr);
            let errors = errors.trim();
            let detail = if errors.is_empty() {
                "no error output".to_owned()
            } else {
                truncate(errors, 300)
            };
            let code = exit_code.map_or_else(|| "unknown".to_owned(), |code| code.to_string());
            return Err(format!(
                "The Windows radio helper returned an unexpected response (exit code {code}): {detail}"
            ));
        }
    };
    if payload.get("ok").and_then(Value::as_bool) == Some(false) {
        let message = payload
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(format!(
            "The Windows radio helper failed: {}",
            truncate(message, 300)
        ));
    }
    Ok(payload)
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut shortened: String = text.chars().take(limit).collect();
    shortened.push('…');
    shortened
}

async fn run(script: &str, timeout: Duration, cancel: &CancellationToken) -> Result<Value, String> {
    if cancel.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    #[cfg(not(windows))]
    {
        let _ = (script, timeout);
        Err("Device control is only available on Windows".into())
    }
    #[cfg(windows)]
    {
        // Windows PowerShell expects UTF-16LE for -EncodedCommand.
        let encoded = STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        );
        let mut command = tokio::process::Command::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = process_wrap::tokio::CommandWrap::from(command);
        command.wrap(process_wrap::tokio::KillOnDrop);
        command
            .wrap(process_wrap::tokio::CreationFlags(
                windows::Win32::System::Threading::CREATE_NO_WINDOW,
            ))
            .wrap(process_wrap::tokio::JobObject);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Cannot start the Windows radio helper: {error}"))?;
        let stdout = child
            .stdout()
            .take()
            .ok_or("The Windows radio helper has no output stream")?;
        let stderr = child
            .stderr()
            .take()
            .ok_or("The Windows radio helper has no error stream")?;
        let operation = async {
            let (status, stdout, stderr) = tokio::try_join!(
                async { child.wait().await.map_err(|error| error.to_string()) },
                read_limited(stdout),
                read_limited(stderr),
            )?;
            parse_output(status.code(), &stdout, &stderr)
        };
        tokio::select! {
            _ = cancel.cancelled() => Err("Operation cancelled".into()),
            result = tokio::time::timeout(timeout, operation) => {
                result.map_err(|_| "The Windows radio helper did not respond in time".to_owned())?
            }
        }
    }
}
