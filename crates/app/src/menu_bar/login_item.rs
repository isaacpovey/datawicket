#![expect(
    unsafe_code,
    reason = "ServiceManagement has no other interface, and nothing else calls it"
)]

use objc2::rc::Retained;
use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::error::AppError;

/// From `packaging/launch-agents`, and in `Contents/Library/LaunchAgents` of the bundle. It starts
/// the app with `--background`, which the login item that every app has cannot do.
const START_AT_LOGIN: &str = "io.github.isaacpovey.datawicket.login.plist";

/// Whether macOS starts the app at login already, or would if the person allowed it in System
/// Settings.
pub fn is_registered() -> bool {
    // SAFETY: It only reads what macOS knows about the object, which is alive here.
    let status = unsafe { start_at_login().status() };
    status == SMAppServiceStatus::Enabled || status == SMAppServiceStatus::RequiresApproval
}

/// Only works for an app in a signed bundle.
pub fn register() -> Result<(), AppError> {
    // SAFETY: The object is alive here, and the binding turns the error pointer into a result.
    let registered = unsafe { start_at_login().registerAndReturnError() };
    registered.map_err(|error| AppError::LoginItem {
        reason: error.localizedDescription().to_string(),
    })
}

fn start_at_login() -> Retained<SMAppService> {
    // SAFETY: It only keeps the name, and returns an object that is retained.
    unsafe { SMAppService::agentServiceWithPlistName(&NSString::from_str(START_AT_LOGIN)) }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_bundle_gets_the_file_that_starts_it_at_login() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/launch-agents");
        assert!(folder.join(START_AT_LOGIN).is_file());
    }
}
