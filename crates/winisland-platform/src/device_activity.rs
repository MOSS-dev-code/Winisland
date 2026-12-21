// Modified by MOSS-dev-code, 2026-12;
use crate::PlatformError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceActivity {
    pub camera: Option<bool>,
    /// Microphone capture by another process. The host tracks its own capture
    /// separately so a preference for its indicator cannot hide other apps.
    pub microphone: Option<bool>,
}

pub trait DeviceActivityFeed {
    fn snapshot(&self) -> DeviceActivity;
}

pub trait DeviceActivityProvider {
    fn monitor(&self, wake: fn()) -> Result<Box<dyn DeviceActivityFeed>, PlatformError>;
}
