// Modified by MOSS-dev-code, 2026-12;
//! Platform capability contracts and value types used by the application.
//!
//! This crate has no platform implementation or operating system dependency.

mod audio;
mod caps;
mod computer_use;
mod device_activity;
mod display;
mod error;
mod events;
mod input;
mod media;
mod metrics;
mod notify;
mod shell;
mod values;
mod window;

pub use audio::{AudioMeter, AudioProvider, ProcessCapture, VolumeEndpoint};
pub use caps::Capabilities;
pub use computer_use::ComputerUse;
pub use device_activity::{DeviceActivity, DeviceActivityFeed, DeviceActivityProvider};
pub use display::{BrightnessFeed, DisplayProvider};
pub use error::PlatformError;
pub use events::{AppHandler, PlatformEvent, WakeDeadline};
pub use input::InputHooks;
pub use media::{MediaContext, MediaProvider, MediaSessionHandle, ThumbnailError};
pub use metrics::SystemMetrics;
pub use notify::{NotificationFeed, NotificationProvider};
pub use shell::{InstanceLock, MediaKey, ShellIntegration};
pub use values::*;
pub use window::{
    NativeSurface, SURFACE_TAG_WIN32_HWND, TextInputAction, TextInputState, WindowSystem,
};
