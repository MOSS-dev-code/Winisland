// Modified by MOSS-dev-code, 2026-12;
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, HWND, LPARAM,
    WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK,
    MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW,
    PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR};

pub const UPDATE_FAILED_TEXT: &str = "更新失败，已暂停自动更新。请稍后通过“立即检查”手动重试。";
pub const RESTART_FAILED_TEXT: &str = "新版本已安装，但无法启动主程序，请手动启动 WinIsland。";

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// The low 16 bits of an `HRESULT_FROM_WIN32` value are the Win32 error code.
fn os_error_code(error: &windows::core::Error) -> u32 {
    (error.code().0 & 0xFFFF) as u32
}

fn io_error(error: &windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(os_error_code(error) as i32)
}

/// Atomic replace via `MoveFileExW`. Both paths must be absolute, normalized paths
/// on the same volume; callers only pass paths built from the install directory,
/// the state directory, or the per-user temp directory.
pub fn move_file_replace(source: &Path, destination: &Path) -> io::Result<()> {
    let source = wide(source.as_os_str());
    let destination = wide(destination.as_os_str());
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that outlive the call,
    // and MoveFileExW does not retain the pointers.
    let result = unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    result.map_err(|error| io_error(&error))
}

/// Rename to a destination that must not exist yet.
pub fn move_file_new(source: &Path, destination: &Path) -> io::Result<()> {
    let source = wide(source.as_os_str());
    let destination = wide(destination.as_os_str());
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that outlive the call,
    // and MoveFileExW does not retain the pointers.
    let result = unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    };
    result.map_err(|error| io_error(&error))
}

/// Owns a kernel handle and closes it exactly once.
pub struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: this wrapper owns the handle exclusively and drops it once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct InstanceLock {
    _handle: OwnedHandle,
}

/// Acquires the per-session named mutex that serializes updater instances.
/// `Ok(None)` means another instance holds it.
pub fn acquire_instance_lock() -> Result<Option<InstanceLock>, io::Error> {
    let name = wide(OsStr::new(r"Local\WinIslandUpdater.SingleInstance"));
    // SAFETY: the name is a NUL-terminated UTF-16 string that outlives the call.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
        .map_err(|error| io_error(&error))?;
    // SAFETY: GetLastError reads this thread's last error, set by CreateMutexW directly above.
    let last_error = unsafe { GetLastError() };
    let owned = OwnedHandle(handle);
    if last_error == ERROR_ALREADY_EXISTS {
        Ok(None)
    } else {
        Ok(Some(InstanceLock { _handle: owned }))
    }
}

/// Opens the main program process once and keeps the handle so a recycled PID can
/// never be mistaken for the original process. `Ok(None)` means no such process.
pub fn open_process(pid: u32) -> Result<Option<OwnedHandle>, ()> {
    let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: OpenProcess takes no pointers and returns a new handle or an error.
    match unsafe { OpenProcess(access, false, pid) } {
        Ok(handle) => Ok(Some(OwnedHandle(handle))),
        Err(error) if os_error_code(&error) == ERROR_INVALID_PARAMETER.0 => Ok(None),
        Err(_) => Err(()),
    }
}

/// True once the process handle is signaled. `timeout_ms == 0` only polls.
pub fn wait_process(handle: &OwnedHandle, timeout_ms: u32) -> bool {
    // SAFETY: the handle is a live process handle owned by the caller; waiting does not consume it.
    unsafe { WaitForSingleObject(handle.raw(), timeout_ms) == WAIT_OBJECT_0 }
}

struct CloseRequest {
    pid: u32,
    posted: u32,
}

/// Posts `WM_CLOSE` to every top-level window owned by `pid`. Returns how many
/// posts succeeded. Never terminates the process.
pub fn request_close(pid: u32) -> u32 {
    let mut request = CloseRequest { pid, posted: 0 };
    let lparam = LPARAM((&mut request as *mut CloseRequest) as isize);
    // SAFETY: EnumWindows invokes the callback synchronously on this thread with
    // `lparam`; `request` stays alive and exclusively borrowed for the whole call.
    let _ = unsafe { EnumWindows(Some(enum_close_windows), lparam) };
    request.posted
}

unsafe extern "system" fn enum_close_windows(window: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the `&mut CloseRequest` passed by request_close, which
    // EnumWindows invokes synchronously while that borrow is alive.
    let request = unsafe { &mut *(lparam.0 as *mut CloseRequest) };
    let mut window_pid = 0u32;
    // SAFETY: window is supplied by EnumWindows and window_pid is a valid out pointer.
    unsafe { GetWindowThreadProcessId(window, Some(&mut window_pid)) };
    if window_pid == request.pid {
        // SAFETY: posting a pointer-free message to an arbitrary top-level window is safe.
        if unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok() {
            request.posted += 1;
        }
    }
    // Keep enumerating every top-level window.
    BOOL(1)
}

fn message_box(text: &str, caption: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let caption: Vec<u16> = caption.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: both buffers are NUL-terminated UTF-16 and outlive this synchronous
    // call; a null owner window is explicitly allowed by MessageBoxW.
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(caption.as_ptr()), style) }
}

/// Native confirmation dialog. Only an explicit "yes" answer returns true.
pub fn confirm_update(version: &str) -> bool {
    let text = format!("发现新版本 v{version}，是否立即更新？");
    let result = message_box(
        &text,
        "WinIsland 更新",
        MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
    );
    result.0 == IDYES.0
}

pub fn notify_update_failed() {
    let _ = message_box(
        UPDATE_FAILED_TEXT,
        "WinIsland 更新",
        MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
    );
}

/// Shown when the new files were committed successfully but the main program
/// could not be started afterwards. The update itself is never rolled back.
pub fn notify_restart_failed() {
    let _ = message_box(
        RESTART_FAILED_TEXT,
        "WinIsland 更新",
        MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
    );
}
