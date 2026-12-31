// Modified by MOSS-dev-code, 2026-12;
use std::path::{Path, PathBuf};

use crate::{
    Hotkey, HourFormat, LocalDateTime, LunarDate, PlatformError, TrayAction, TrayLabels, TrayTheme,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    NextTrack,
    PreviousTrack,
}

/// Shell services are synchronous. Call blocking operations away from rendering;
/// returned guards own their resources, errors never panic, and methods are not reentrant.
pub trait ShellIntegration {
    fn set_plugin_commands(&self, commands: &[crate::PluginCommand]) -> Vec<(u64, PlatformError)>;
    fn poll_plugin_commands(&self) -> Vec<u64>;
    /// Returns the configuration directory, using a fallback if OS lookup fails.
    fn config_dir(&self) -> PathBuf;
    /// Returns the data directory, using a fallback if OS lookup fails.
    fn data_dir(&self) -> PathBuf;
    /// Returns the log directory, using a fallback if OS lookup fails.
    fn log_dir(&self) -> PathBuf;
    /// Returns the OS locale, or the default locale on failure.
    fn locale(&self) -> String;
    /// Reads local wall time from the OS.
    fn local_datetime(&self) -> LocalDateTime;
    /// Reads the user's 12/24-hour clock style, or 24-hour zero-padded on failure.
    fn hour_format(&self) -> HourFormat;
    /// Converts a Gregorian date to the Chinese lunisolar calendar; `None` on failure.
    fn lunar_date(&self, year: u16, month: u16, day: u16) -> Option<LunarDate>;
    /// Converts text to simplified Chinese, or returns original text on failure.
    fn to_simplified(&self, text: &str) -> String;
    /// Opens a URL, or returns a shell error.
    fn open_url(&self, url: &str) -> Result<(), PlatformError>;
    /// Reveals a path, or returns a shell error.
    fn reveal_path(&self, path: &Path) -> Result<(), PlatformError>;
    /// Reads the autostart entry, or returns a registry error.
    fn autostart_enabled(&self) -> Result<bool, PlatformError>;
    /// Changes the autostart entry, or returns a registry error.
    fn set_autostart(&self, enabled: bool) -> Result<(), PlatformError>;
    /// Acquires a process lock; `None` means another instance owns it.
    fn acquire_single_instance(
        &self,
        key: &str,
    ) -> Result<Option<Box<dyn InstanceLock>>, PlatformError>;
    /// Starts a replacement process, or returns a spawn error.
    fn restart(&self, args: &[String]) -> Result<(), PlatformError>;
    /// Shows a blocking fatal error dialog; returns after dismissal.
    fn fatal_dialog(&self, title: &str, body: &str);
    /// Shows a blocking information dialog; returns after dismissal.
    fn information_dialog(&self, title: &str, body: &str);
    /// Shows a blocking confirmation dialog; false means cancel or backend failure.
    fn confirm_information(&self, title: &str, body: &str) -> bool;
    /// Installs the tray icon, or returns an unavailable/backend error.
    fn tray_install(&self, theme: TrayTheme, labels: TrayLabels) -> Result<(), PlatformError>;
    /// Updates the tray icon, or returns a backend error.
    fn tray_update(&self, theme: TrayTheme, labels: TrayLabels) -> Result<(), PlatformError>;
    /// Drains pending tray actions; empty means no action.
    fn poll_tray_events(&self) -> Vec<TrayAction>;
    /// Returns a counter that changes whenever the clipboard contents change.
    fn clipboard_sequence(&self) -> u32;
    /// Reads up to `max_chars` of clipboard text; `None` when no text is available.
    fn clipboard_text(&self, max_chars: usize) -> Option<String>;
    /// Replaces the clipboard with Unicode text, taking ownership for the system clipboard.
    fn set_clipboard_text(&self, text: &str) -> Result<(), PlatformError>;
    /// The system HTTP proxy as a URL when one is switched on; `None` otherwise.
    fn system_proxy(&self) -> Option<String>;
    /// Registers a system-wide hotkey, or returns an unavailable/backend error.
    fn register_hotkey(&self, hotkey: Hotkey) -> Result<(), PlatformError>;
    /// Drains presses of the registered hotkey; zero means no press.
    fn poll_hotkey_presses(&self) -> u32;
    /// Activates a packaged app on a dedicated STA thread; false means not found.
    fn activate_app(&self, app_user_model_id: &str) -> Result<bool, PlatformError>;
    /// Opens an installed application by name, or a Windows settings URI, off the rendering thread.
    fn launch_application(&self, name: &str) -> Result<String, PlatformError>;
    /// Activates a media app on a dedicated STA thread; false means not found.
    fn activate_media_app(&self, source_app_id: &str) -> Result<bool, PlatformError>;
    /// Sends a system media key to the foreground media key listener.
    fn send_media_key(&self, key: MediaKey) -> Result<(), PlatformError>;
    /// Moves a known local media app that has no SMTC seek command to a track fraction.
    fn seek_media_fallback(
        &self,
        source_app_id: &str,
        fraction: f32,
    ) -> Result<bool, PlatformError>;
    /// Clicks a known local media app's playback-mode control when it has no SMTC repeat or
    /// shuffle command. Returns false for an unknown app or when its window is unavailable.
    fn cycle_playback_mode_fallback(&self, source_app_id: &str) -> Result<bool, PlatformError>;
    /// Decodes an image with the OS imaging stack as a fallback for formats the built-in
    /// decoder does not support, scales its longest side to at most `max_side`, flattens
    /// transparency onto white, and returns JPEG bytes. Blocking; call off the UI thread.
    fn decode_image_jpeg(&self, path: &Path, max_side: u32) -> Result<Vec<u8>, PlatformError>;
    /// Reports whether a running executable's file name contains this case-insensitive fragment.
    fn process_running_matching(&self, executable_fragment: &str) -> bool;
}

/// Owns a single-instance OS lock until dropped.
pub trait InstanceLock {}
