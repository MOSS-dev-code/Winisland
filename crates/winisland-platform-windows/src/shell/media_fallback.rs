// Modified by MOSS-dev-code, 2026-12;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClientRect, GetWindowThreadProcessId, PostMessageW,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
};
use windows::core::w;
use winisland_platform::PlatformError;

use crate::process;

const BODIAN_PROCESS: &str = "bodian_pc.exe";
const MODE_CENTER_RIGHT_OF_CENTER: f32 = 130.0;
const MODE_CENTER_ABOVE_BOTTOM: f32 = 43.0;

pub(super) fn seek(source_app_id: &str, fraction: f32) -> Result<bool, PlatformError> {
    if !source_app_id.eq_ignore_ascii_case(BODIAN_PROCESS) || !fraction.is_finite() {
        return Ok(false);
    }
    let Some(view) = bodian_view() else {
        return Ok(false);
    };
    let mut client = RECT::default();
    // SAFETY: `client` is a valid writable RECT and `view` is live.
    if unsafe { GetClientRect(view, &mut client) }.is_err() {
        return Ok(false);
    }
    let width = client.right.saturating_sub(client.left);
    let height = client.bottom.saturating_sub(client.top);
    if width <= 0 || height <= 0 {
        return Ok(false);
    }

    // Bobo Music places its seek slider 4 logical pixels from each side and
    // draws it 10 logical pixels high above the bottom edge.
    // SAFETY: `view` is a live window; the call has no pointer arguments.
    let dpi = unsafe { GetDpiForWindow(view) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let margin = (4.0 * scale).round().max(1.0) as i32;
    let track_width = (width - 2 * margin).max(1);
    let x =
        margin + (fraction.clamp(0.0, 1.0) * track_width.saturating_sub(1) as f32).round() as i32;
    let y = height - margin - (5.0 * scale).round().max(1.0) as i32;
    if x < 0 || x >= width || y < 0 || y >= height || x > i32::from(u16::MAX) {
        return Ok(false);
    }
    click(view, x, y);
    Ok(true)
}

/// Bodian has no SMTC session of its own, and its playback-mode glyph only advances by one
/// step per click. The home and now-playing layouts share this bottom-bar control position.
pub(super) fn cycle_playback_mode(source_app_id: &str) -> Result<bool, PlatformError> {
    if !source_app_id.eq_ignore_ascii_case(BODIAN_PROCESS) {
        return Ok(false);
    }
    let Some(view) = bodian_view() else {
        return Ok(false);
    };
    let mut client = RECT::default();
    // SAFETY: `client` is a valid writable RECT and `view` is live.
    if unsafe { GetClientRect(view, &mut client) }.is_err() {
        return Ok(false);
    }
    let width = client.right.saturating_sub(client.left);
    let height = client.bottom.saturating_sub(client.top);
    if width <= 0 || height <= 0 {
        return Ok(false);
    }
    // SAFETY: `view` is a live window; the call has no pointer arguments.
    let dpi = unsafe { GetDpiForWindow(view) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let x = (width as f32 / 2.0 + MODE_CENTER_RIGHT_OF_CENTER * scale).round() as i32;
    let y = (height as f32 - MODE_CENTER_ABOVE_BOTTOM * scale).round() as i32;
    if x < 0 || x >= width || y < 0 || y >= height || x > i32::from(u16::MAX) {
        return Ok(false);
    }
    click(view, x, y);
    thread::sleep(Duration::from_millis(80));
    Ok(true)
}

fn bodian_view() -> Option<HWND> {
    // SAFETY: The window class name is a static NUL-terminated literal.
    let window = match unsafe { FindWindowW(w!("BODIAN_FLUTTER_WIN32_WINDOW"), None) } {
        Ok(window) if !window.is_invalid() => window,
        _ => return None,
    };
    if !belongs_to_bodian(window) {
        return None;
    }
    // SAFETY: `window` is a live window, and the child class is a static literal.
    match unsafe { FindWindowExW(Some(window), None, w!("FLUTTERVIEW"), None) } {
        Ok(view) if !view.is_invalid() => Some(view),
        _ => None,
    }
}

fn click(view: HWND, x: i32, y: i32) {
    let lparam = LPARAM((((y as u32) << 16) | (x as u32 & 0xffff)) as isize);

    // SAFETY: Posting messages to the owning Flutter view crosses no pointer
    // ownership boundary and is handled by the target window's message loop.
    unsafe {
        let _ = PostMessageW(Some(view), WM_MOUSEMOVE, WPARAM(0), lparam);
    }
    thread::sleep(Duration::from_millis(25));
    // SAFETY: The target has a live message queue owned by Bobo Music.
    unsafe {
        let _ = PostMessageW(Some(view), WM_LBUTTONDOWN, WPARAM(1), lparam);
    }
    thread::sleep(Duration::from_millis(35));
    // SAFETY: This balances the posted button-down message at the same point.
    unsafe {
        let _ = PostMessageW(Some(view), WM_LBUTTONUP, WPARAM(0), lparam);
    }
}

fn belongs_to_bodian(window: HWND) -> bool {
    let mut process_id = 0;
    // SAFETY: `process_id` is writable and `window` is a live window.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process_id));
    }
    if process_id == 0 {
        return false;
    }
    process::open(process_id)
        .and_then(|process| process::executable_name(*process))
        .is_some_and(|name| name.eq_ignore_ascii_case(BODIAN_PROCESS))
}
