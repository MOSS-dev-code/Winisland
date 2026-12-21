// Modified by MOSS-dev-code, 2026-12;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn instance() -> &'static Mutex<Animator> {
    static ANIMATOR: OnceLock<Mutex<Animator>> = OnceLock::new();
    ANIMATOR.get_or_init(|| Mutex::new(Animator::default()))
}

pub(crate) fn point(owner: &str, window: &str, pointer: &Value, timeout_ms: u64) -> bool {
    let Ok(mut animator) = instance().lock() else {
        return false;
    };
    let params = json!({
        "owner": owner,
        "window": window,
        "pointer": pointer,
        "timeoutMs": timeout_ms,
    });
    match animator.request("point", params) {
        Ok(()) => true,
        Err(error) => {
            log::warn!("Computer Use pointer animation failed: {error}");
            false
        }
    }
}

pub(crate) fn settle(owner: &str, window: &str) {
    let Ok(mut animator) = instance().lock() else {
        return;
    };
    if let Err(error) = animator.request("settle", json!({"owner": owner, "window": window})) {
        log::warn!("Computer Use window animation failed: {error}");
    }
}

pub(crate) fn clear(owner: &str) {
    let Ok(mut animator) = instance().lock() else {
        return;
    };
    if animator.running.is_none() {
        return;
    }
    if let Err(error) = animator.request("clear", json!({"owner": owner})) {
        log::warn!("Computer Use animation clear failed: {error}");
    }
}

pub(crate) fn set_reduced_motion(reduced: bool) {
    let Ok(mut animator) = instance().lock() else {
        return;
    };
    if let Err(error) = animator.set_reduced_motion(reduced) {
        log::warn!("Computer Use animation configuration failed: {error}");
    }
}

#[derive(Default)]
struct Animator {
    running: Option<Running>,
    reduced_motion: bool,
    next_id: u64,
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Animator {
    fn request(&mut self, method: &str, mut params: Value) -> Result<(), String> {
        if self.running.is_none() {
            self.start()?;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let Some(object) = params.as_object_mut() else {
            return Err("animation parameters must be an object".into());
        };
        object.insert("id".into(), json!(id));
        object.insert("method".into(), json!(method));
        let frame = serde_json::to_string(&params).map_err(|error| error.to_string())?;
        let Some(running) = self.running.as_mut() else {
            return Err("animator is not running".into());
        };
        let result = running
            .stdin
            .write_all(frame.as_bytes())
            .and_then(|()| running.stdin.write_all(b"\n"))
            .and_then(|()| running.stdin.flush())
            .map_err(|error| error.to_string())
            .and_then(|()| running.read_reply(id));
        if result.is_err() {
            self.running = None;
        }
        result
    }

    fn set_reduced_motion(&mut self, reduced: bool) -> Result<(), String> {
        if self.running.is_none() {
            // Configure lazily when the next operation starts the process.
            self.reduced_motion = reduced;
            return Ok(());
        }
        self.reduced_motion = reduced;
        self.request("configure", json!({"reducedMotion": reduced}))
    }

    fn start(&mut self) -> Result<(), String> {
        let executable = executable_path()?;
        let mut command = Command::new(&executable);
        command
            .current_dir(
                executable
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new(".")),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = command
            .spawn()
            .map_err(|error| format!("cannot start the animation helper: {error}"))?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            return Err("the animation helper has no input".into());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err("the animation helper has no output".into());
        };
        self.running = Some(Running {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        });
        if self.reduced_motion
            && let Err(error) = self.request("configure", json!({"reducedMotion": true}))
        {
            self.running = None;
            return Err(error);
        }
        Ok(())
    }
}

impl Running {
    fn read_reply(&mut self, id: u64) -> Result<(), String> {
        let mut line = String::new();
        loop {
            line.clear();
            let read = self
                .stdout
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                return Err("the animation helper closed its output".into());
            }
            let Ok(reply) = serde_json::from_str::<Value>(line.trim_end()) else {
                continue;
            };
            if reply.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = reply.get("error").and_then(Value::as_str) {
                return Err(error.to_owned());
            }
            return Ok(());
        }
    }
}

impl Drop for Animator {
    fn drop(&mut self) {
        if let Some(mut running) = self.running.take() {
            let _ = running
                .stdin
                .write_all(b"{\"method\":\"clear\",\"id\":0,\"owner\":\"winisland\"}\n");
        }
    }
}

fn executable_path() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let Some(directory) = executable.parent() else {
        return Err("the WinIsland executable has no directory".into());
    };
    let path = directory
        .join("cua-animator")
        .join("win32-x64")
        .join("dsh-cua-animator.exe");
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "the animation helper is not installed at {}",
            path.display()
        ))
    }
}
