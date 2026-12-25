use std::sync::Arc;

use datawicket_core::APP_NAME;
use datawicket_runtime::{ConsentId, PendingConsent};
use datawicket_ui::window_surface;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, SystemNotification, TitlebarOptions, Window,
    WindowBounds, WindowId, WindowOptions, px, size,
};

use super::{
    Asking,
    aws_notice::{self, show_expired_sessions},
    sheet::ConnectSheet,
    words::name_of,
};
use crate::{
    actions::{CloseTab, CloseWindow},
    alert::{self, Afterwards},
    error::AppError,
    main_window, notifications,
    services::Services,
};

const NOTIFICATION: SharedString = SharedString::new_static("connect-agent");

/// Asks in a window of its own while the main window is closed.
struct SmallWindow {
    services: Services,
    state: State,
    notified: Option<ConsentId>,
}

enum State {
    Closed,
    Opening,
    Open(ConsentId, AnyWindowHandle),
}

/// Follows the questions until the app quits.
pub fn show_without_main_window(services: Services, cx: &mut App) {
    let asking = services.asking.clone();
    show_expired_sessions(&services, cx);
    let small = cx.new(|_| SmallWindow {
        services: services.clone(),
        state: State::Closed,
        notified: None,
    });
    let following = small.clone();
    cx.observe(&asking, move |_, cx| {
        following.update(cx, SmallWindow::follow);
    })
    .detach();
    let closing = small.clone();
    cx.on_window_closed(move |cx, closed| {
        let closing = closing.clone();
        // It can be the one that closed the window.
        cx.defer(move |cx| closing.update(cx, |small, cx| small.closed(closed, cx)));
    })
    .detach();
    notifications::on_click(
        move |response, cx| {
            if response.tag == NOTIFICATION {
                return small.update(cx, SmallWindow::answer_now);
            }
            aws_notice::answered((response, &services), cx);
        },
        cx,
    );
}

impl SmallWindow {
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.notify(cx);
        let question = match main_window::is_open(cx) {
            true => None,
            false => self.services.asking.read(cx).to_show().cloned(),
        };
        let wanted = question.as_ref().map(|it| it.id);
        match self.state {
            // Looks again once it is open.
            State::Opening => return,
            State::Open(shown, _) if Some(shown) == wanted => return,
            State::Open(_, window) => {
                self.state = State::Closed;
                // An error means that it is closed already.
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .unwrap_or(());
            }
            State::Closed => {}
        }
        if let Some(question) = question {
            self.open(question, cx);
        }
    }

    fn open(&mut self, question: Arc<PendingConsent>, cx: &mut Context<Self>) {
        let id = question.id;
        self.state = State::Opening;
        let services = self.services.clone();
        let options = options(cx);
        let opening = cx.open_window(options, move |window, cx| {
            let sheet = cx.new(|cx| ConnectSheet::new((question, services), (window, cx)));
            sheet.focus_handle(cx).focus(window, cx);
            let view = cx.new(|_| SheetAlone(sheet));
            datawicket_ui::window_root(view, window, cx)
        });
        cx.spawn(async move |small, cx| {
            let opened = opening.await;
            let followed = small.update(cx, |small, cx| match opened {
                Ok(window) => {
                    small.state = State::Open(id, window.into());
                    small.follow(cx);
                }
                Err(error) => {
                    small.state = State::Closed;
                    alert::show(AppError::window(&error), Afterwards::KeepRunning, cx);
                }
            });
            // The app may be quitting.
            followed.unwrap_or(());
        })
        .detach();
    }

    /// Closing the window is no answer.
    fn closed(&mut self, closed: WindowId, cx: &mut Context<Self>) {
        match self.state {
            State::Open(question, window) if window.window_id() == closed => {
                self.state = State::Closed;
                let asking = &self.services.asking;
                asking.update(cx, |asking, cx| asking.put_aside(question, cx));
            }
            // It can have been the main window, with the question in it.
            State::Open(..) | State::Opening | State::Closed => self.follow(cx),
        }
    }

    /// Once for each question, when nobody is looking at the app.
    fn notify(&mut self, cx: &mut Context<Self>) {
        let question = self.services.asking.read(cx).to_show();
        let id = question.map(|it| it.id);
        if id == self.notified {
            return;
        }
        if self.notified.take().is_some() {
            cx.dismiss_system_notification(&NOTIFICATION).detach();
        }
        let caller = question.map(|it| &it.caller);
        let Some(caller) = caller.filter(|_| cx.active_window().is_none()) else {
            return;
        };
        let name = name_of((&caller.identity, &caller.name));
        cx.show_system_notification(SystemNotification {
            tag: NOTIFICATION,
            title: format!("{name} wants to use your databases").into(),
            body: format!("Open {APP_NAME} to choose what it can see.").into(),
            actions: Vec::new(),
        });
        self.notified = id;
    }

    fn answer_now(&mut self, cx: &mut Context<Self>) {
        match self.state {
            State::Open(_, window) => {
                cx.activate(true);
                // An error means that it closed just now.
                window
                    .update(cx, |_, window, _| window.activate_window())
                    .unwrap_or(());
            }
            State::Opening => cx.activate(true),
            State::Closed => {
                let asking = &self.services.asking;
                asking.update(cx, Asking::show_again);
                main_window::open(cx);
            }
        }
    }
}

struct SheetAlone(Entity<ConnectSheet>);

impl Render for SheetAlone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_surface(cx)
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .child(self.0.clone())
    }
}

/// In front of other apps, but the keyboard stays where the person is typing.
fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(500.), px(640.)),
            cx,
        ))),
        window_min_size: Some(size(px(420.), px(420.))),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..TitlebarOptions::default()
        }),
        focus: false,
        ..WindowOptions::default()
    }
}
