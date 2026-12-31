use std::cell::Cell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::Input::Ime::{
    GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, SetFocus, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetWindowThreadProcessId};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, ES_LEFT, ES_NOHIDESEL, GetForegroundWindow,
    GetWindowTextLengthW, GetWindowTextW, LWA_ALPHA, MSG, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowPos,
    SetWindowTextW, ShowWindow, WINDOW_STYLE, WM_KEYDOWN, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};
use winisland_platform::{Rect, TextInputAction, TextInputState};

use super::r#loop::wake;

thread_local! {
    static ACTIVE: Cell<isize> = const { Cell::new(0) };
    static ACTION: Cell<Option<TextInputAction>> = const { Cell::new(None) };
}

/// A native single-line EDIT control owned by the overlay.
///
/// The overlay draws its own glass field, so the editor is layered at nearly zero alpha and
/// sits over the text area. Keeping it real and focused is what gives Windows a text control
/// to target with IME, accessibility and built-in voice typing.
pub(super) struct NativeTextInput {
    hwnd: HWND,
}

impl NativeTextInput {
    pub(super) fn new(owner: HWND) -> windows::core::Result<Self> {
        let edit_style = ES_LEFT | ES_AUTOHSCROLL | ES_NOHIDESEL;
        let style =
            WINDOW_STYLE(WS_POPUP.0 | WS_VISIBLE.0 | u32::try_from(edit_style).unwrap_or_default());
        // SAFETY: `owner` is a live overlay window owned by this UI thread. The textual
        // EDIT class is provided by Windows and accepts a null instance and init pointer.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("EDIT"),
                w!(""),
                style,
                0,
                0,
                10,
                10,
                Some(owner),
                None,
                None,
                None,
            )
            .map_err(|error| {
                log::warn!("Native text input window creation failed: {error}");
                error
            })?
        };
        // SAFETY: `hwnd` is the live EDIT control just created on this thread.
        if let Err(error) = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA) } {
            log::warn!("Native text input transparency setup failed: {error}");
            // SAFETY: `hwnd` is a live child created above and is discarded after cleanup.
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(error);
        }
        ACTIVE.with(|active| active.set(hwnd.0 as isize));
        ACTION.with(|action| action.set(None));
        Ok(Self { hwnd })
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

/// Places, shows and focuses the editor over the custom-drawn field.
pub(super) fn show(hwnd: HWND, area: Rect) {
    place(hwnd, area, SWP_SHOWWINDOW | SWP_NOZORDER | SWP_NOACTIVATE);
    ACTION.with(|action| action.set(None));
    // SAFETY: `hwnd` is a live text control owned by this UI thread. The click on the island
    // may not have activated our process, so temporarily join the foreground input queue before
    // asking Windows to focus the editor. That is what routes keyboard input and system voice
    // typing to the real EDIT control instead of leaving them with the previous application.
    unsafe {
        let foreground = GetForegroundWindow();
        let current = GetCurrentThreadId();
        let foreground_thread = if foreground.0.is_null() || foreground == hwnd {
            0
        } else {
            GetWindowThreadProcessId(foreground, None)
        };
        let attached = foreground_thread != 0
            && foreground_thread != current
            && AttachThreadInput(current, foreground_thread, true).as_bool();
        if foreground != hwnd {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        let focused = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(current, foreground_thread, false);
        }
        if let Err(error) = focused {
            log::warn!("Native text input cannot take focus: {error}");
        }
        if GetForegroundWindow() != hwnd {
            log::warn!("Native text input is focused without owning the foreground queue");
        }
    }
}

/// Follows the opening animation without changing the focused control.
pub(super) fn move_to(hwnd: HWND, area: Rect) {
    place(hwnd, area, SWP_NOZORDER | SWP_NOACTIVATE);
}

fn place(
    hwnd: HWND,
    area: Rect,
    flags: windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS,
) {
    let width = (area.right - area.left).max(1);
    let height = (area.bottom - area.top).max(1);
    // SAFETY: `hwnd` is a live window owned by this UI thread; the rectangle is in the
    // coordinate space of its input-window parent.
    if let Err(error) =
        unsafe { SetWindowPos(hwnd, None, area.left, area.top, width, height, flags) }
    {
        log::debug!("Native text input reposition failed: {error}");
    }
}

pub(super) fn hide(hwnd: HWND) {
    ACTION.with(|action| action.set(None));
    // SAFETY: `hwnd` is a live child created by this module.
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
}

pub(super) fn state(hwnd: HWND) -> TextInputState {
    // SAFETY: `hwnd` is a live EDIT control owned by this thread.
    let length = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut buffer = vec![0u16; length + 1];
    // SAFETY: the buffer is writable for its full length and the HWND is live.
    let read = unsafe { GetWindowTextW(hwnd, &mut buffer) }.max(0) as usize;
    let text = String::from_utf16_lossy(&buffer[..read.min(buffer.len())]);
    // SAFETY: the message has no pointer parameters, so NULL wParam/lParam are valid; the low
    // word of the result is the selection anchor.
    let selection = unsafe { SendMessageW(hwnd, EM_GETSEL, None, None) }.0 as u64;
    let caret = byte_index(&text, (selection & 0xffff) as usize);
    let preedit = composition_text(hwnd);
    // SAFETY: GetFocus queries this UI thread's focus window and accepts no arguments.
    let focused = unsafe { GetFocus() } == hwnd;
    TextInputState {
        text,
        caret,
        preedit,
        focused,
    }
}

pub(super) fn set_text(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `hwnd` is live and `wide` is an initialized, null-terminated UTF-16 buffer that
    // outlives this synchronous call.
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) };
    let end = WPARAM(text.encode_utf16().count());
    // SAFETY: the message carries offsets by value; no pointers are passed.
    unsafe {
        SendMessageW(hwnd, EM_SETSEL, Some(end), Some(LPARAM(end.0 as isize)));
    }
}

impl Drop for NativeTextInput {
    fn drop(&mut self) {
        ACTION.with(|action| action.set(None));
        ACTIVE.with(|active| {
            if active.get() == self.hwnd.0 as isize {
                active.set(0);
            }
        });
        // SAFETY: the child was created by this module; destroying an already destroyed child
        // returns an error that has no further consequence during window teardown.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Tracks editor messages that need the custom field to repaint. Enter and Escape are consumed
/// only when there is no active IME composition, so those keys still commit or cancel candidates.
/// Returns true when the message was consumed.
pub(super) fn handle_message(message: &MSG) -> bool {
    let active = ACTIVE.with(Cell::get);
    if active == 0 || message.hwnd.0 as isize != active {
        return false;
    }
    let hwnd = HWND(active as *mut core::ffi::c_void);
    if message.message == WM_KEYDOWN {
        let key = VIRTUAL_KEY(message.wParam.0 as u16);
        if matches!(key, VK_RETURN | VK_ESCAPE) && !is_composing(hwnd) {
            let repeated = message.lParam.0 & (1 << 30) != 0;
            if !repeated {
                let action = if key == VK_RETURN {
                    TextInputAction::Submit
                } else {
                    TextInputAction::Dismiss
                };
                ACTION.with(|pending| {
                    if pending.get().is_none() {
                        pending.set(Some(action));
                    }
                });
            }
            wake();
            return true;
        }
    }
    wake();
    false
}

pub(super) fn take_action() -> Option<TextInputAction> {
    ACTION.with(Cell::take)
}

fn is_composing(hwnd: HWND) -> bool {
    // SAFETY: `hwnd` is the live native editor during IME input.
    let context = unsafe { ImmGetContext(hwnd) };
    if context.is_invalid() {
        return false;
    }
    // SAFETY: a null buffer with zero length queries the composition buffer size only.
    let length = unsafe { ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0) };
    // SAFETY: the context was obtained from `hwnd` above.
    let _ = unsafe { ImmReleaseContext(hwnd, context) };
    length > 0
}

fn composition_text(hwnd: HWND) -> String {
    // SAFETY: `hwnd` is a live native editor and the context is released before returning.
    let context = unsafe { ImmGetContext(hwnd) };
    if context.is_invalid() {
        return String::new();
    }
    // SAFETY: a null buffer with zero length queries the composition buffer size only.
    let length = unsafe { ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0) };
    if length <= 0 {
        // SAFETY: the context was obtained from `hwnd` above.
        let _ = unsafe { ImmReleaseContext(hwnd, context) };
        return String::new();
    }
    let mut units = vec![0u16; length as usize / 2];
    // SAFETY: `units` is writable for `length` bytes and the context is live.
    let read = unsafe {
        ImmGetCompositionStringW(
            context,
            GCS_COMPSTR,
            Some(units.as_mut_ptr().cast()),
            length as u32,
        )
    };
    // SAFETY: the context was obtained from `hwnd` above.
    let _ = unsafe { ImmReleaseContext(hwnd, context) };
    if read <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&units[..(read as usize / 2).min(units.len())])
}

fn byte_index(text: &str, utf16_offset: usize) -> usize {
    let mut units = 0usize;
    for (index, character) in text.char_indices() {
        if units >= utf16_offset {
            return index;
        }
        units += character.len_utf16();
    }
    text.len()
}
