use datawicket_core::APP_NAME;
use datawicket_ui::{ActiveTokens, Availability, Button, title, window_surface};
use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use tokio::sync::OwnedMutexGuard;

use crate::{
    actions::{CloseTab, CloseWindow},
    agents::{Press, Presses},
    alert::{self, Afterwards},
    error::AppError,
};

/// A window of its own that says one thing. An alert of macOS would hold up everything else in the
/// app until it is read, and with it what agents wait for.
pub struct Notice {
    pub title: String,
    pub message: String,
    /// Closes it, as closing the window does.
    pub fine: &'static str,
    pub instead: (&'static str, fn(&mut App)),
}

impl Notice {
    /// In front of other apps, but the keyboard stays where the person is typing.
    /// The next one gets its turn when this one is closed.
    pub async fn show(self, turn: OwnedMutexGuard<()>, cx: &mut AsyncApp) {
        let opening = cx.update(|cx| {
            let options = options(cx);
            cx.open_window(options, |window, cx| {
                let keyboard = cx.focus_handle();
                keyboard.focus(window, cx);
                let shown = cx.new(|cx| Shown::new((self, keyboard, turn), (window, cx)));
                datawicket_ui::window_root(shown, window, cx)
            })
        });
        if let Err(error) = opening.await {
            cx.update(|cx| alert::show(AppError::window(&error), Afterwards::KeepRunning, cx));
        }
    }
}

struct Shown {
    notice: Notice,
    keyboard: FocusHandle,
    _turn: OwnedMutexGuard<()>,
    presses: Presses,
    _keys: Subscription,
    _ready: Task<()>,
}

impl Shown {
    fn new(
        (notice, keyboard, turn): (Notice, FocusHandle, OwnedMutexGuard<()>),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let own = window.window_handle();
        let notice_shown = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle() == own {
                // An error means that the notice is gone.
                notice_shown.update(cx, Self::press).unwrap_or(());
            }
        });
        let mut shown = Self {
            notice,
            keyboard,
            _turn: turn,
            presses: Presses::new(cx.background_executor().now()),
            _keys: keys,
            _ready: Task::ready(()),
        };
        shown.show_when_ready(cx);
        shown
    }

    /// It can appear under a key or click that was meant for something else.
    fn press(&mut self, cx: &mut Context<Self>) {
        match self.presses.press(cx.background_executor().now()) {
            Press::Early => {
                cx.stop_propagation();
                self.show_when_ready(cx);
            }
            Press::Quick | Press::Refused | Press::Meant => {}
        }
    }

    fn show_when_ready(&mut self, cx: &mut Context<Self>) {
        let left = self.presses.left(cx.background_executor().now());
        self._ready = cx.spawn(async move |shown, cx| {
            cx.background_executor().timer(left).await;
            // An error means that the notice is gone.
            shown.update(cx, |_, cx| cx.notify()).unwrap_or(());
        });
        cx.notify();
    }
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = &self.notice;
        let (label, act) = notice.instead;
        let availability = match self.presses.looks_open(cx.background_executor().now()) {
            true => Availability::Available,
            false => Availability::Unavailable,
        };
        let button = |label| Button::new(label).availability(availability);
        let instead = button(label).on_click(move |_, window, cx| {
            window.remove_window();
            act(cx);
        });
        let fine = button(notice.fine).on_click(|_, window, _| window.remove_window());
        window_surface(cx)
            .track_focus(&self.keyboard)
            .capture_any_mouse_down(cx.listener(|shown, _, _, cx| shown.press(cx)))
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .px(px(24.))
            .py(px(20.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .line_height(px(20.))
            .child(title(notice.title.clone()))
            .child(
                div()
                    .flex_1()
                    .text_color(cx.tokens().muted)
                    .child(notice.message.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(instead)
                    .child(fine),
            )
    }
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(440.), px(170.)),
            cx,
        ))),
        is_resizable: false,
        is_minimizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..TitlebarOptions::default()
        }),
        focus: false,
        ..WindowOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};
    use tokio::sync::Mutex;

    use super::*;
    use crate::actions;

    #[gpui::test]
    async fn what_was_meant_for_something_else_does_not_close_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            datawicket_ui::init(cx).unwrap();
            actions::init(cx);
        });
        let notice = Notice {
            title: "It is still running".to_owned(),
            message: String::new(),
            fine: "OK",
            instead: ("Quit instead", |_| panic!("nobody chose that")),
        };
        let turn = Arc::<Mutex<()>>::default().lock_owned().await;
        cx.spawn(async move |cx| notice.show(turn, &mut cx.clone()).await)
            .await;
        let window = cx.windows()[0];
        let cx = VisualTestContext::from_window(window, cx).into_mut();
        let size = cx.update(|window, _| window.viewport_size());
        let ok = point(size.width - px(40.), size.height - px(34.));
        // The second one comes late enough for the window, but too soon after the first.
        for wait in [100, 450] {
            cx.executor().advance_clock(Duration::from_millis(wait));
            cx.simulate_click(ok, Modifiers::none());
            cx.simulate_keystrokes("cmd-w");
            assert_eq!(cx.windows().len(), 1);
        }
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.simulate_click(ok, Modifiers::none());
        assert!(cx.windows().is_empty());
    }
}
