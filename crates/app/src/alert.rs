use datawicket_core::APP_NAME;
use gpui::App;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSString;

use crate::error::AppError;

/// What the app does once the person has read the alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Afterwards {
    KeepRunning,
    Quit,
}

/// Shows an error without needing a window, because the window may be what failed.
pub fn show(error: AppError, afterwards: Afterwards, cx: &App) {
    cx.activate(true);
    // An alert runs its own event loop, so it must not hold the app while it is open.
    cx.spawn(async move |cx| {
        run_alert(&error);
        if afterwards == Afterwards::Quit {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// For an error before GPUI has started, when there is no app to come to the front yet.
pub fn show_before_launch(error: &AppError) {
    if let Some(main_thread) = MainThreadMarker::new() {
        let application = NSApplication::sharedApplication(main_thread);
        application.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        application.activate();
    }
    run_alert(error);
}

/// There is no event loop left to come back to, so this holds the app until it was read.
pub fn show_while_quitting(error: &AppError, cx: &App) {
    cx.activate(true);
    run_alert(error);
}

fn run_alert(error: &AppError) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(main_thread);
    alert.setMessageText(&NSString::from_str(&format!(
        "{APP_NAME} ran into a problem"
    )));
    alert.setInformativeText(&NSString::from_str(&error.to_string()));
    alert.runModal();
}
