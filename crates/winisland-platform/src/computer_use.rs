// Modified by MOSS-dev-code, 2026-12;
/// Access to the native Computer Use sidecar.
///
/// Methods and parameters follow the sidecar protocol; the caller owns approval and
/// policy, and must not dispatch privileged operations without the user's consent.
pub trait ComputerUse: Send + Sync {
    /// Runs one operation and returns its JSON result.
    fn request(&self, method: &str, params: &str) -> Result<String, String>;

    /// Enables or reduces pointer and window feedback animations.
    fn set_animations_enabled(&self, _enabled: bool) {}

    /// Clears the feedback drawings owned by WinIsland.
    fn clear_animations(&self) {}

    /// Takes pending window-activity rows for the current connection.
    fn take_window_activity(&self) -> Result<String, String> {
        Ok("[]".into())
    }
}
