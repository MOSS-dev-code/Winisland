// Modified by MOSS-dev-code, 2026-12;
use super::AppConfig;

pub const CONFIG_VERSION: u32 = 2;

/// Stamps a config that was loaded as `from_version` with the current version.
///
/// Returns `true` when the config changed and therefore has to be written back.
pub fn migrate(config: &mut AppConfig, from_version: u32) -> bool {
    if from_version >= CONFIG_VERSION {
        return false;
    }
    if from_version < 2 {
        // Version 1 stored the update interval in hours (1-24). Updates are now scheduled
        // in days, so old values cannot be carried over without changing their meaning.
        config.update_check_interval = 7.0;
        config.update_channel = "stable".to_string();
    }
    config.config_version = CONFIG_VERSION;
    true
}
