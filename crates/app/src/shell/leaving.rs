//! Closing the window or quitting gives up what is not saved anywhere, so it asks first.

use gpui::{App, Context, SharedString, Window};
use gpui_component::WindowExt;

use super::{Purpose, Shell};
use crate::{agents::sheet_in, main_window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    Window,
    App,
}

impl Leaving {
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Window => ("Close the window?", "Discard and close"),
            Self::App => ("Quit without saving?", "Discard and quit"),
        }
    }

    fn leave(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Window => window.remove_window(),
            Self::App => main_window::quit_after_guide(cx),
        }
    }
}

impl Shell {
    /// The text of a console comes back after a restart, so only changes to rows are lost.
    fn lost_on_leaving(&self, cx: &App) -> Vec<SharedString> {
        let tabs = self.tabs.iter().filter(|tab| match tab.purpose {
            Purpose::Object(_) => true,
            Purpose::Work(_) | Purpose::Form(_) | Purpose::Page(_) => false,
        });
        tabs.filter_map(|tab| {
            let lost = tab.view.lost_on_close(cx)?;
            Some(format!("{}: {lost}", tab.view.title(cx)).into())
        })
        .collect()
    }

    /// The guide cannot be closed while it has something to lose, so the question goes above it. Not
    /// above a connect sheet, or a second click on the question could answer that.
    fn is_behind_the_guide(&self, cx: &App) -> bool {
        !self.services.guide.read(cx).can_go() && sheet_in((&self.services, cx)).is_none()
    }

    /// Whether nothing would be lost. Otherwise asks, and leaves after a yes.
    pub fn can_leave(
        &mut self,
        leaving: Leaving,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> bool {
        let lost = self.lost_on_leaving(cx);
        if lost.is_empty() {
            return true;
        }
        // It may be this question already.
        if window.has_active_dialog(cx) && !self.is_behind_the_guide(cx) {
            return false;
        }
        if let Some(asked) = self.asked_to_leave.take() {
            window.close_dialog_by_id(asked, cx);
        }
        let (title, leave) = leaving.words();
        let lost = SharedString::from(lost.join("\n"));
        let asked = window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .title(title)
                .description(lost.clone())
                .show_cancel(true)
                .ok_text(leave)
                .on_ok(move |_, window, cx| {
                    leaving.leave(window, cx);
                    true
                })
        });
        self.asked_to_leave = Some(asked);
        false
    }

    /// For the red button. A shortcut goes through [`Self::close_window`].
    pub(super) fn ask_before_closing(window: &Window, cx: &Context<Self>) {
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let can_leave = |shell: &mut Self, cx: &mut Context<Self>| {
                shell.can_leave(Leaving::Window, (window, cx))
            };
            // Without a shell there is nothing to lose.
            shell.update(cx, can_leave).unwrap_or(true)
        });
    }

    pub(super) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_leave(Leaving::Window, (window, cx)) {
            window.remove_window();
        }
    }
}
