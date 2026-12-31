// Modified by MOSS-dev-code, 2026-12;
mod attrs;
mod hit_test;
mod r#loop;
pub(crate) mod styles;
mod text_input;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::Touch::{RegisterTouchWindow, TWF_WANTPALM};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic,
    SW_RESTORE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow,
};
use winisland_platform::{
    AppHandler, BackdropCaptureFrame, BackdropCaptureRequest, CursorKind, DisplayProvider,
    HitRegion, HostBackdropParams, MonitorId, MonitorInfo, NativeSurface, OverlaySpec,
    OverlayStyles, PlatformError, SettingsSpec, TextInputAction, TextInputState, Theme, WindowId,
    WindowPosition, WindowSize, WindowSystem,
};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use winit::platform::windows::{MonitorHandleExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Theme as WinitTheme, Window, WindowAttributes};

use crate::backdrop::{HostBackdrop, WindowBackdrop};
use crate::capture::BackdropCapture;
use crate::display::WindowsDisplay;

pub use r#loop::wake;

pub struct WindowsWindowSystem;

struct WindowRecord {
    plugin_capture: bool,
    plugin_keyboard: bool,
    host_backdrop: Option<Rc<HostBackdrop>>,
    window_backdrop: Option<Rc<WindowBackdrop>>,
    input: Option<Rc<hit_test::InputWindow>>,
    text_input: Option<text_input::NativeTextInput>,
    backdrop_capture: Option<Rc<BackdropCapture>>,
    skip_taskbar: Option<bool>,
    window: Arc<Window>,
    backdrop: Option<Arc<Window>>,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, WindowRecord>> = RefCell::new(HashMap::new());
}

static SYSTEM: WindowsWindowSystem = WindowsWindowSystem;

pub fn system() -> &'static WindowsWindowSystem {
    &SYSTEM
}

fn get_window(id: WindowId) -> Option<Arc<Window>> {
    WINDOWS.with(|windows| {
        windows
            .borrow()
            .get(&id)
            .map(|record| record.window.clone())
    })
}

fn with_window<T>(id: WindowId, f: impl FnOnce(&Window) -> T) -> Option<T> {
    let window = get_window(id)?;
    Some(f(&window))
}

fn create_window(
    event_loop: &ActiveEventLoop,
    attributes: WindowAttributes,
) -> Result<Arc<Window>, PlatformError> {
    event_loop
        .create_window(attributes)
        .map(Arc::new)
        .map_err(PlatformError::backend)
}

fn register_window(
    window: Arc<Window>,
    backdrop: Option<Arc<Window>>,
    input: Option<Rc<hit_test::InputWindow>>,
) -> WindowId {
    for touch_window in std::iter::once(&window).chain(input.as_ref().map(|input| &input.window)) {
        if let Some(hwnd) = window_hwnd(touch_window) {
            // SAFETY: The live window was created on this event-loop thread and owns hwnd.
            if let Err(error) = unsafe { RegisterTouchWindow(HWND(hwnd as *mut _), TWF_WANTPALM) } {
                log::warn!("Touch input registration failed: {error}");
            }
        }
    }
    let id = WindowId(u64::from(window.id()));
    let record = WindowRecord {
        plugin_capture: false,
        plugin_keyboard: false,
        host_backdrop: None,
        window_backdrop: None,
        input,
        text_input: None,
        backdrop_capture: None,
        skip_taskbar: None,
        window,
        backdrop,
    };
    WINDOWS.with(|windows| {
        windows.borrow_mut().insert(id, record);
    });
    id
}

fn get_input_window(id: WindowId) -> Option<Arc<Window>> {
    WINDOWS.with(|windows| {
        windows.borrow().get(&id).map(|record| {
            record
                .input
                .as_ref()
                .map_or_else(|| record.window.clone(), |input| input.window.clone())
        })
    })
}

fn native_text_input(id: WindowId) -> Option<HWND> {
    WINDOWS.with(|windows| {
        windows.borrow().get(&id).and_then(|record| {
            record
                .text_input
                .as_ref()
                .map(text_input::NativeTextInput::hwnd)
        })
    })
}

fn screen_text_input_area(
    id: WindowId,
    area: winisland_platform::Rect,
) -> Option<winisland_platform::Rect> {
    let origin = get_input_window(id)?.inner_position().ok()?;
    Some(winisland_platform::Rect {
        left: origin.x + area.left,
        top: origin.y + area.top,
        right: origin.x + area.right,
        bottom: origin.y + area.bottom,
    })
}

pub(super) fn input_owner(id: WindowId) -> Option<WindowId> {
    WINDOWS.with(|windows| {
        windows.borrow().iter().find_map(|(owner, record)| {
            record
                .input
                .as_ref()
                .filter(|input| WindowId(u64::from(input.window.id())) == id)
                .map(|_| *owner)
        })
    })
}

pub(super) fn sync_input_window(id: WindowId) {
    let pair = WINDOWS.with(|windows| {
        let windows = windows.borrow();
        let record = windows.get(&id)?;
        Some((record.window.clone(), record.input.clone()?))
    });
    if let Some((window, input)) = pair {
        input.sync(&window);
    }
}

fn monitor_id(monitor: &MonitorHandle) -> MonitorId {
    MonitorId(monitor.hmonitor() as usize as u64)
}

fn available_monitors() -> Vec<MonitorHandle> {
    if let Some(handles) =
        r#loop::with_active_event_loop(|event_loop| event_loop.available_monitors().collect())
    {
        return handles;
    }
    let window = WINDOWS.with(|windows| {
        windows
            .borrow()
            .values()
            .next()
            .map(|record| record.window.clone())
    });
    window
        .map(|window| window.available_monitors().collect())
        .unwrap_or_default()
}

fn target_monitor_handle(window: &Window, index: i32) -> Option<MonitorHandle> {
    if index < 0 {
        return window
            .primary_monitor()
            .or_else(|| window.current_monitor());
    }
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_STATE_FLAGS, DISPLAY_DEVICEW, EnumDisplayDevicesW,
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows::core::BOOL;

    let mut active_index = 0usize;
    let mut device_index = 0u32;
    let target_name = loop {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: device is initialized with the required structure size and is writable.
        let found = unsafe { EnumDisplayDevicesW(None, device_index, &mut device, 0) }.as_bool();
        if !found {
            break None;
        }
        device_index += 1;
        if (device.StateFlags & DISPLAY_DEVICE_ACTIVE) != DISPLAY_DEVICE_STATE_FLAGS(0) {
            if active_index == index as usize {
                break Some(
                    String::from_utf16_lossy(&device.DeviceName)
                        .trim_end_matches('\0')
                        .to_string(),
                );
            }
            active_index += 1;
        }
    }?;
    unsafe extern "system" fn collect_monitor(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: EnumDisplayMonitors invokes this synchronously while the Vec is alive.
        let found = unsafe { &mut *(data.0 as *mut Vec<(String, RECT)>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: MONITORINFOEXW begins with MONITORINFO and cbSize includes the full struct.
        if unsafe { GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) }.as_bool() {
            found.push((
                String::from_utf16_lossy(&info.szDevice)
                    .trim_end_matches('\0')
                    .to_string(),
                info.monitorInfo.rcMonitor,
            ));
        }
        BOOL(1)
    }
    let mut native_monitors = Vec::<(String, RECT)>::new();
    // SAFETY: The callback is synchronous and receives a valid pointer to native_monitors.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM((&mut native_monitors as *mut Vec<(String, RECT)>) as isize),
        )
    };
    if let Some((_, rect)) = native_monitors
        .iter()
        .find(|(name, _)| name == &target_name)
        && let Some(monitor) = window.available_monitors().find(|monitor| {
            let position = monitor.position();
            let size = monitor.size();
            position.x == rect.left
                && position.y == rect.top
                && size.width == (rect.right - rect.left) as u32
                && size.height == (rect.bottom - rect.top) as u32
        })
    {
        return Some(monitor);
    }
    window
        .primary_monitor()
        .or_else(|| window.current_monitor())
}

fn window_hwnd(window: &Window) -> Option<usize> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as usize),
        _ => None,
    }
}

impl WindowSystem for WindowsWindowSystem {
    fn set_plugin_input(&self, id: WindowId, capture: bool, keyboard: bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
        let state = WINDOWS.with(|windows| {
            let mut windows = windows.borrow_mut();
            let record = windows.get_mut(&id)?;
            let input_window = record
                .input
                .as_ref()
                .map_or(&record.window, |input| &input.window);
            let hwnd = window_hwnd(input_window).map(|hwnd| HWND(hwnd as *mut _))?;
            let changed_capture = record.plugin_capture != capture;
            let changed_keyboard = record.plugin_keyboard != keyboard;
            record.plugin_capture = capture;
            record.plugin_keyboard = keyboard;
            Some((
                input_window.clone(),
                hwnd,
                changed_capture,
                changed_keyboard,
            ))
        });
        if let Some((window, hwnd, changed_capture, changed_keyboard)) = state {
            if changed_capture {
                // SAFETY: The window belongs to this UI thread; capture is released only for its owner.
                unsafe {
                    if capture {
                        let _ = SetCapture(hwnd);
                    } else if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
            }
            styles::set_keyboard_input(hwnd, keyboard);
            if changed_keyboard {
                window.set_ime_allowed(keyboard);
                if keyboard {
                    window.focus_window();
                }
            }
        }
    }
    fn run(&self, handler: &mut dyn AppHandler) -> Result<(), PlatformError> {
        let result = r#loop::run(handler);
        let records = WINDOWS.with(|windows| std::mem::take(&mut *windows.borrow_mut()));
        drop(records);
        result
    }

    fn exit(&self) {
        r#loop::exit();
    }

    fn create_overlay(&self, spec: OverlaySpec) -> Result<WindowId, PlatformError> {
        r#loop::with_active_event_loop(|event_loop| {
            let backdrop = create_window(event_loop, attrs::backdrop_attributes())?;
            let _ = backdrop.set_cursor_hittest(false);
            let owner = window_hwnd(&backdrop)
                .ok_or(PlatformError::Unavailable("Win32 backdrop window handle"))?
                as isize;
            let window = create_window(event_loop, attrs::overlay_attributes(spec, owner))?;
            let _ = window.set_cursor_hittest(false);
            let hwnd = window_hwnd(&window)
                .ok_or(PlatformError::Unavailable("Win32 overlay window handle"))?;
            let input = Rc::new(hit_test::InputWindow::new(create_window(
                event_loop,
                attrs::input_attributes(spec, hwnd as isize),
            )?)?);
            if let Some(hwnd) = window_hwnd(&input.window) {
                styles::enforce_overlay_window_styles(HWND(hwnd as *mut _), true);
            }
            input.sync(&window);
            Ok(register_window(window, Some(backdrop), Some(input)))
        })
        .ok_or(PlatformError::Unavailable("active event loop"))?
    }

    fn create_settings(&self, spec: SettingsSpec) -> Result<WindowId, PlatformError> {
        r#loop::with_active_event_loop(|event_loop| {
            let monitor = spec.monitor.and_then(|id| {
                event_loop
                    .available_monitors()
                    .find(|monitor| monitor_id(monitor) == id)
            });
            let attributes = attrs::settings_attributes(spec, monitor.as_ref());
            let window = create_window(event_loop, attributes)?;
            if !spec.visible_on_create
                && let Some(hwnd) = window_hwnd(&window)
            {
                styles::disable_non_client_rendering(HWND(hwnd as *mut _));
            }
            Ok(register_window(window, None, None))
        })
        .ok_or(PlatformError::Unavailable("active event loop"))?
    }

    fn destroy_window(&self, id: WindowId) {
        let record = WINDOWS.with(|windows| windows.borrow_mut().remove(&id));
        drop(record);
    }

    fn request_redraw(&self, id: WindowId) {
        let _ = with_window(id, Window::request_redraw);
    }

    fn set_visible(&self, id: WindowId, visible: bool) {
        let _ = with_window(id, |window| window.set_visible(visible));
        sync_input_window(id);
    }

    fn is_visible(&self, id: WindowId) -> bool {
        with_window(id, |window| window.is_visible().unwrap_or(false)).unwrap_or(false)
    }

    fn set_position(&self, id: WindowId, position: WindowPosition) {
        let _ = with_window(id, |window| {
            window.set_outer_position(PhysicalPosition::new(position.x, position.y));
        });
        sync_input_window(id);
    }

    fn position(&self, id: WindowId) -> Option<WindowPosition> {
        with_window(id, |window| {
            window.outer_position().ok().map(|position| WindowPosition {
                x: position.x,
                y: position.y,
            })
        })
        .flatten()
    }

    fn size(&self, id: WindowId) -> Option<WindowSize> {
        with_window(id, |window| {
            let size = window.outer_size();
            WindowSize {
                width: size.width,
                height: size.height,
            }
        })
    }

    fn inner_size(&self, id: WindowId) -> WindowSize {
        with_window(id, |window| {
            let size = window.inner_size();
            WindowSize {
                width: size.width,
                height: size.height,
            }
        })
        .unwrap_or_default()
    }

    fn request_inner_size(&self, id: WindowId, size: WindowSize) -> bool {
        let settings_window = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .is_some_and(|record| record.backdrop.is_none())
        });
        if settings_window && let Some(accepted) = r#loop::request_dpi_inner_size(id, size) {
            return accepted;
        }
        with_window(id, |window| {
            let _ = window.request_inner_size(PhysicalSize::new(size.width, size.height));
        })
        .is_some()
    }

    fn scale_factor(&self, id: WindowId) -> f64 {
        with_window(id, Window::scale_factor).unwrap_or(1.0)
    }

    fn set_hit_regions(&self, id: WindowId, regions: &[HitRegion]) {
        let input = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.input.clone())
        });
        if let Some(input) = input {
            if let Err(error) = input.set_regions(regions) {
                log::warn!("Input region update failed: {error}");
            }
        } else {
            let _ = with_window(id, |window| hit_test::set_hit_regions(window, regions));
        }
    }

    fn begin_drag(&self, id: WindowId) {
        let _ = with_window(id, |window| window.drag_window());
    }

    fn set_minimized(&self, id: WindowId, minimized: bool) {
        let _ = with_window(id, |window| window.set_minimized(minimized));
    }

    fn bring_to_front(&self, id: WindowId) -> bool {
        let Some(window) = get_window(id) else {
            return false;
        };
        let Some(hwnd) = window_hwnd(&window).map(|hwnd| HWND(hwnd as *mut _)) else {
            return false;
        };
        // SAFETY: hwnd belongs to a live window created on this event-loop thread. All calls
        // below are synchronous window-management operations; the temporary input attachment is
        // always released before returning.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            // The overlay usually owns the foreground when its settings gear is clicked, but
            // Windows' foreground lock can reject a plain SetForegroundWindow from a background
            // process. Join the current foreground thread's input queue just for the activation.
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
            let _ = BringWindowToTop(hwnd);
            let positioned = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
            .is_ok();
            let activated = SetForegroundWindow(hwnd).as_bool();
            if attached {
                let _ = AttachThreadInput(current, foreground_thread, false);
            }
            // A settings window is an ordinary app window, not an always-on-top overlay.
            let raised = positioned
                && SetWindowPos(
                    hwnd,
                    Some(windows::Win32::UI::WindowsAndMessaging::HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                )
                .is_ok();
            let ok = GetForegroundWindow() == hwnd;
            if !ok || !raised {
                log::warn!(
                    "Window activation was not fully accepted (foreground={ok}, raised={raised}, requested={activated})"
                );
            }
            ok
        }
    }

    fn set_maximized(&self, id: WindowId, maximized: bool) {
        let _ = with_window(id, |window| window.set_maximized(maximized));
    }

    fn is_maximized(&self, id: WindowId) -> bool {
        with_window(id, Window::is_maximized).unwrap_or(false)
    }

    fn is_minimized(&self, id: WindowId) -> Option<bool> {
        with_window(id, Window::is_minimized).flatten()
    }

    fn primary_monitor(&self) -> Option<MonitorId> {
        if let Some(monitor) =
            r#loop::with_active_event_loop(|event_loop| event_loop.primary_monitor()).flatten()
        {
            return Some(monitor_id(&monitor));
        }
        WINDOWS.with(|windows| {
            windows
                .borrow()
                .values()
                .next()
                .and_then(|record| record.window.primary_monitor())
                .as_ref()
                .map(monitor_id)
        })
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        let Ok(native) = WindowsDisplay.monitors() else {
            return Vec::new();
        };
        let handles = available_monitors();
        if handles.is_empty() {
            return native;
        }
        handles
            .into_iter()
            .filter_map(|handle| {
                native
                    .iter()
                    .find(|info| info.id == monitor_id(&handle))
                    .map(|info| {
                        let mut info = info.clone();
                        info.scale_factor = handle.scale_factor();
                        info.refresh_rate_millihertz = handle.refresh_rate_millihertz();
                        info
                    })
            })
            .collect()
    }

    fn target_monitor(&self, id: WindowId, index: i32) -> Option<MonitorId> {
        with_window(id, |window| {
            target_monitor_handle(window, index)
                .as_ref()
                .map(monitor_id)
        })
        .flatten()
    }

    fn native_surface(&self, id: WindowId) -> Option<NativeSurface> {
        let window = get_window(id)?;
        let hwnd = window_hwnd(&window)?;
        Some(
            NativeSurface::from_win32_hwnd(hwnd, Some(window))
                .with_redraw_callback(Arc::new(move || r#loop::request_redraw(id))),
        )
    }

    fn apply_overlay_styles(&self, id: WindowId, styles: OverlayStyles) {
        let skip_taskbar_changed = WINDOWS.with(|windows| {
            windows.borrow_mut().get_mut(&id).is_some_and(|record| {
                record.skip_taskbar.replace(styles.skip_taskbar) != Some(styles.skip_taskbar)
            })
        });
        let keyboard = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .is_some_and(|record| record.plugin_keyboard)
        });
        let input = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.input.as_ref().map(|input| input.window.clone()))
        });
        for window in get_window(id).into_iter().chain(input) {
            if let Some(hwnd) = window_hwnd(&window) {
                styles::enforce_overlay_window_styles(
                    windows::Win32::Foundation::HWND(hwnd as *mut _),
                    styles.topmost,
                );
                if keyboard {
                    styles::set_keyboard_input(HWND(hwnd as *mut _), true);
                }
            }
            if skip_taskbar_changed {
                window.set_skip_taskbar(styles.skip_taskbar);
            }
        }
    }

    fn theme(&self, id: WindowId) -> Option<Theme> {
        with_window(id, |window| {
            window.theme().map(|theme| match theme {
                WinitTheme::Light => Theme::Light,
                WinitTheme::Dark => Theme::Dark,
            })
        })
        .flatten()
    }

    fn set_cursor(&self, id: WindowId, cursor: CursorKind) {
        if let Some(window) = get_input_window(id) {
            window.set_cursor(match cursor {
                CursorKind::Default => CursorIcon::Default,
                CursorKind::Pointer => CursorIcon::Pointer,
            });
        }
    }

    fn set_text_input(&self, id: WindowId, area: Option<winisland_platform::Rect>) {
        let is_overlay = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .is_some_and(|record| record.input.is_some())
        });
        if !is_overlay {
            let _ = with_window(id, |window| {
                window.set_ime_allowed(area.is_some());
                if let Some(area) = area {
                    window.set_ime_cursor_area(
                        PhysicalPosition::new(area.left, area.top),
                        PhysicalSize::new(
                            (area.right - area.left).max(1) as u32,
                            (area.bottom - area.top).max(1) as u32,
                        ),
                    );
                }
            });
            return;
        }
        let Some(area) = area else {
            if let Some(edit) = native_text_input(id) {
                text_input::hide(edit);
            }
            return;
        };
        let mut hwnd = native_text_input(id);
        if hwnd.is_none() {
            let Some(owner) = get_window(id).and_then(|window| window_hwnd(&window)) else {
                return;
            };
            // SAFETY: the overlay window handle belongs to a live window on this UI thread.
            let created = match text_input::NativeTextInput::new(HWND(owner as *mut _)) {
                Ok(input) => input,
                Err(error) => {
                    log::warn!("Native text input creation failed: {error}");
                    return;
                }
            };
            hwnd = Some(created.hwnd());
            WINDOWS.with(|windows| {
                if let Some(record) = windows.borrow_mut().get_mut(&id) {
                    record.text_input = Some(created);
                }
            });
        }
        let Some(edit) = hwnd else { return };
        if let Some(input_window) = get_input_window(id) {
            input_window.set_ime_allowed(false);
        }
        if let Some(area) = screen_text_input_area(id, area) {
            text_input::show(edit, area);
        }
    }

    fn update_text_input_area(&self, id: WindowId, area: winisland_platform::Rect) {
        if let Some(edit) = native_text_input(id)
            && let Some(area) = screen_text_input_area(id, area)
        {
            text_input::move_to(edit, area);
        }
    }

    fn text_input_state(&self, id: WindowId) -> Option<TextInputState> {
        Some(text_input::state(native_text_input(id)?))
    }

    fn take_text_input_action(&self, id: WindowId) -> Option<TextInputAction> {
        native_text_input(id)?;
        text_input::take_action()
    }

    fn set_text_input_text(&self, id: WindowId, text: &str) {
        if let Some(edit) = native_text_input(id) {
            text_input::set_text(edit, text);
        }
    }

    fn set_titlebar_theme(&self, id: WindowId, is_light: bool) {
        let _ = with_window(id, |window| {
            if let Some(hwnd) = window_hwnd(window) {
                styles::set_titlebar_theme(
                    windows::Win32::Foundation::HWND(hwnd as *mut _),
                    is_light,
                );
            }
        });
    }

    fn start_host_backdrop(&self, id: WindowId) -> Result<(), PlatformError> {
        let (window, backdrop) = WINDOWS
            .with(|windows| {
                windows
                    .borrow()
                    .get(&id)
                    .map(|record| (record.window.clone(), record.backdrop.clone()))
            })
            .ok_or(PlatformError::Unavailable("overlay window"))?;
        let backdrop = backdrop.ok_or(PlatformError::Unavailable("backdrop window"))?;
        let host_backdrop =
            Rc::new(HostBackdrop::new(&window, &backdrop).map_err(PlatformError::Backend)?);
        WINDOWS.with(|windows| {
            if let Some(record) = windows.borrow_mut().get_mut(&id) {
                record.host_backdrop = Some(host_backdrop);
            }
        });
        Ok(())
    }

    fn update_host_backdrop(
        &self,
        id: WindowId,
        params: HostBackdropParams,
    ) -> Result<bool, PlatformError> {
        let host_backdrop = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.host_backdrop.clone())
        });
        let Some(host_backdrop) = host_backdrop else {
            return Ok(false);
        };
        if let Err(error) = host_backdrop.update(params) {
            self.release_host_backdrop(id);
            return Err(PlatformError::backend(error));
        }
        Ok(true)
    }

    fn hide_host_backdrop(&self, id: WindowId) {
        let host_backdrop = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.host_backdrop.clone())
        });
        if let Some(host_backdrop) = host_backdrop {
            host_backdrop.hide();
        }
    }

    fn release_host_backdrop(&self, id: WindowId) {
        let host_backdrop = WINDOWS.with(|windows| {
            windows
                .borrow_mut()
                .get_mut(&id)
                .and_then(|record| record.host_backdrop.take())
        });
        drop(host_backdrop);
    }

    fn start_window_backdrop(&self, id: WindowId) -> Result<(), PlatformError> {
        let window = get_window(id).ok_or(PlatformError::Unavailable("settings window"))?;
        let window_backdrop =
            Rc::new(WindowBackdrop::new(&window).map_err(PlatformError::Backend)?);
        WINDOWS.with(|windows| {
            if let Some(record) = windows.borrow_mut().get_mut(&id) {
                record.window_backdrop = Some(window_backdrop);
            }
        });
        Ok(())
    }

    fn update_window_backdrop(&self, id: WindowId, rect: [f32; 4], radius: f32) -> bool {
        let window_backdrop = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.window_backdrop.clone())
        });
        let Some(window_backdrop) = window_backdrop else {
            return false;
        };
        if let Err(error) = window_backdrop.update(rect, radius) {
            log::warn!("Window backdrop update failed: {error}");
            let released = WINDOWS.with(|windows| {
                windows
                    .borrow_mut()
                    .get_mut(&id)
                    .and_then(|record| record.window_backdrop.take())
            });
            drop(released);
            return false;
        }
        true
    }

    fn start_backdrop_capture(&self, id: WindowId, adapter_luid: u64) -> Result<(), PlatformError> {
        self.stop_backdrop_capture(id);
        let windows = WINDOWS
            .with(|windows| {
                windows.borrow().get(&id).map(|record| {
                    std::iter::once(record.window.clone())
                        .chain(record.backdrop.clone())
                        .chain(record.input.as_ref().map(|input| input.window.clone()))
                        .collect::<Vec<_>>()
                })
            })
            .ok_or(PlatformError::Unavailable("overlay window"))?;
        let handles = windows
            .iter()
            .map(|window| {
                window_hwnd(window)
                    .map(|hwnd| HWND(hwnd as *mut _))
                    .ok_or(PlatformError::Unavailable("overlay handle"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let capture = Rc::new(
            BackdropCapture::new(
                &handles,
                adapter_luid,
                Arc::new(move || r#loop::request_redraw(id)),
            )
            .map_err(PlatformError::Backend)?,
        );
        WINDOWS.with(|windows| {
            if let Some(record) = windows.borrow_mut().get_mut(&id) {
                record.backdrop_capture = Some(capture);
            }
        });
        Ok(())
    }

    fn update_backdrop_capture(
        &self,
        id: WindowId,
        request: BackdropCaptureRequest,
    ) -> Option<BackdropCaptureFrame> {
        let capture = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&id)
                .and_then(|record| record.backdrop_capture.clone())
        })?;
        capture.update(request)
    }

    fn stop_backdrop_capture(&self, id: WindowId) {
        let capture = WINDOWS.with(|windows| {
            windows
                .borrow_mut()
                .get_mut(&id)
                .and_then(|record| record.backdrop_capture.take())
        });
        drop(capture);
    }
}
