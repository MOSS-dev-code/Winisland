// Modified by MOSS-dev-code, 2026-12;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Owned, PWSTR};

pub(crate) fn open(process_id: u32) -> Option<Owned<HANDLE>> {
    // SAFETY: The requested access only queries identity, and the new handle is owned by the guard.
    unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)
            .ok()
            .map(|process| Owned::new(process))
    }
}

pub(crate) fn app_user_model_id(process: HANDLE) -> Option<String> {
    let mut length = 0;
    // SAFETY: The first call only queries the required buffer length.
    if unsafe { GetApplicationUserModelId(process, &mut length, None) } != ERROR_INSUFFICIENT_BUFFER
        || length == 0
    {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: The buffer has the length reported by the first call.
    if unsafe { GetApplicationUserModelId(process, &mut length, Some(PWSTR(buffer.as_mut_ptr()))) }
        != ERROR_SUCCESS
    {
        return None;
    }
    buffer.truncate(length.saturating_sub(1) as usize);
    String::from_utf16(&buffer).ok()
}

pub(crate) fn executable_name(process: HANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer is writable for `length` UTF-16 code units.
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

pub(crate) fn running(executable_name: &str) -> bool {
    let expected = Path::new(executable_name)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(executable_name);
    // SAFETY: the snapshot has no caller-owned pointers and is closed below.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = false;
    // SAFETY: `snapshot` is live and `entry` is initialized with its required structure size.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while more {
        let end = entry
            .szExeFile
            .iter()
            .position(|character| *character == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if name.eq_ignore_ascii_case(expected) {
            found = true;
            break;
        }
        // SAFETY: `snapshot` is live and `entry` was initialized by the previous enumeration call.
        more = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: `snapshot` is a live handle returned by `CreateToolhelp32Snapshot` and is closed once.
    let _ = unsafe { CloseHandle(snapshot) };
    found
}
