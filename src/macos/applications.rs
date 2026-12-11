//! macOS application discovery glue.

use crate::core::uninstaller::{self, AppInfo, RunningApps};

/// Discover installed applications across the standard macOS locations.
pub fn installed_apps() -> Vec<AppInfo> {
    uninstaller::discover_apps(&uninstaller::default_app_dirs(), &RunningApps::detect())
}
