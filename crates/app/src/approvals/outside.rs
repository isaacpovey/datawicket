//! What reaches the person while the main window is closed or behind something else.

use std::sync::Arc;

use datawicket_runtime::{PendingApproval, QuestionId};
use datawicket_ui::window_surface;
use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Subscription, SystemNotification,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowId, WindowOptions, px, size,
};
use gpui_component::Root;

use super::{
    CONTEXT, agent_of, in_short, open_tagged,
    request::{Place, Request},
    request_view::with_keys,
    tag,
};
use crate::{
    actions::{CloseTab, CloseWindow},
    alert::{self, Afterwards},
    error::AppError,
    main_window, notifications,
    services::Services,
};

/// Sends notifications, and answers a click on one with a window that is only about that question.
pub struct Outside {
    services: Services,
    told: Vec<Told>,
    window: SmallWindow,
}

/// A question that the person can know of.
struct Told {
    question: QuestionId,
    /// `None` when the main window was in front, which has a badge.
    notification: Option<SharedString>,
}

enum SmallWindow {
    Closed,
    Opening(QuestionId),
    Open(WindowHandle<Root>),
}

struct Current(Entity<Outside>);

impl Global for Current {}

/// Follows the questions until the app quits.
pub fn follow_without_main_window(services: Services, cx: &mut App) {
    let waiting = services.waiting.clone();
    let outside = cx.new(|_| Outside {
        services,
        told: Vec::new(),
        window: SmallWindow::Closed,
    });
    cx.set_global(Current(outside.clone()));
    let quitting = outside.clone();
    // macOS would keep them, and a click could not open anything any more.
    cx.on_app_quit(move |cx| {
        let told = quitting.update(cx, |outside, _| std::mem::take(&mut outside.told));
        let notifications = told.into_iter().filter_map(|told| told.notification);
        let going = notifications.map(|it| cx.dismiss_system_notification(&it));
        let going: Vec<_> = going.collect();
        async {
            for gone in going {
                gone.await;
            }
        }
    })
    .detach();
    let following = outside.clone();
    cx.observe(&waiting, move |_, cx| following.update(cx, Outside::tell))
        .detach();
    cx.on_window_closed(move |cx, closed| {
        let closing = outside.clone();
        // It can be the one that closed the window.
        cx.defer(move |cx| closing.update(cx, |outside, cx| outside.closed(closed, cx)));
    })
    .detach();
    notifications::on_click(|response, cx| open_tagged(&response.tag, cx), cx);
}

impl Outside {
    pub fn services(cx: &App) -> &Services {
        &cx.global::<Current>().0.read(cx).services
    }

    /// In front of other apps, because the person asked for it.
    pub fn open(question: QuestionId, cx: &mut App) {
        let outside = cx.global::<Current>().0.clone();
        outside.update(cx, |outside, cx| outside.show(question, cx));
    }

    fn show(&mut self, id: QuestionId, cx: &mut Context<Self>) {
        let Some(question) = self.services.waiting.read(cx).find(id).cloned() else {
            return;
        };
        cx.activate(true);
        match self.window {
            SmallWindow::Closed => self.open_window(question, cx),
            SmallWindow::Opening(_) => self.window = SmallWindow::Opening(id),
            SmallWindow::Open(window) => {
                let shown = window.update(cx, |root, window, cx| {
                    window.activate_window();
                    let alone = root.view().clone().downcast::<Alone>().ok()?;
                    alone.update(cx, |alone, cx| alone.show(question, (window, cx)));
                    Some(())
                });
                // An error means that it closed just now.
                shown.unwrap_or(None);
            }
        }
    }

    fn open_window(&mut self, question: Arc<PendingApproval>, cx: &mut Context<Self>) {
        self.window = SmallWindow::Opening(question.id);
        let services = self.services.clone();
        let options = options(cx);
        let opening = cx.open_window(options, move |window, cx| {
            let alone = cx.new(|cx| Alone::new((question, services), (window, cx)));
            alone.focus_handle(cx).focus(window, cx);
            datawicket_ui::window_root(alone, window, cx)
        });
        cx.spawn(async move |outside, cx| {
            let opened = opening.await;
            let followed = outside.update(cx, |outside, cx| match opened {
                Ok(window) => outside.opened(window, cx),
                Err(error) => {
                    outside.window = SmallWindow::Closed;
                    alert::show(AppError::window(&error), Afterwards::KeepRunning, cx);
                }
            });
            // The app may be quitting.
            followed.unwrap_or(());
        })
        .detach();
    }

    /// Another question can have been asked for while it opened.
    fn opened(&mut self, window: WindowHandle<Root>, cx: &mut Context<Self>) {
        let wanted = match self.window {
            SmallWindow::Opening(wanted) => Some(wanted),
            SmallWindow::Closed | SmallWindow::Open(_) => None,
        };
        self.window = SmallWindow::Open(window);
        if let Some(wanted) = wanted {
            self.show(wanted, cx);
        }
    }

    /// Closing a window is no answer. What still waits must not be forgotten with it.
    fn closed(&mut self, closed: WindowId, cx: &mut Context<Self>) {
        if matches!(self.window, SmallWindow::Open(window) if window.window_id() == closed) {
            self.window = SmallWindow::Closed;
        }
        if !main_window::is_open(cx) {
            self.told.retain(|told| told.notification.is_some());
            self.tell(cx);
        }
    }

    /// Once about each question.
    fn tell(&mut self, cx: &mut Context<Self>) {
        let waiting = self.services.waiting.clone();
        let waiting = waiting.read(cx);
        let (told, gone) = std::mem::take(&mut self.told)
            .into_iter()
            .partition(|told| waiting.find(told.question).is_some());
        self.told = told;
        let new = waiting
            .questions()
            .filter(|question| !self.told.iter().any(|told| told.question == question.id));
        let new: Vec<_> = new.map(Arc::clone).collect();
        for notification in gone.into_iter().filter_map(|told: Told| told.notification) {
            cx.dismiss_system_notification(&notification).detach();
        }
        let has_badge = main_window::is_in_front(cx);
        for question in new {
            let notification = (!has_badge).then(|| self.notify(&question, cx));
            self.told.push(Told {
                question: question.id,
                notification,
            });
        }
    }

    fn notify(&self, question: &PendingApproval, cx: &App) -> SharedString {
        let tag = SharedString::from(tag(question.id));
        cx.show_system_notification(SystemNotification {
            tag: tag.clone(),
            title: format!("{} needs approval", agent_of(question)).into(),
            body: in_short(question, &self.services).into(),
            actions: Vec::new(),
        });
        tag
    }
}

/// One question in a window of its own.
struct Alone {
    services: Services,
    request: Entity<Request>,
    keyboard: FocusHandle,
    _focus: Subscription,
}

impl Alone {
    fn new(
        (question, services): (Arc<PendingApproval>, Services),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let keyboard = cx.focus_handle();
        let shown = (question, Place::SmallWindow, services.clone());
        // The buttons go away with an answer and take the focus with them. ⌘W has to work after that.
        let focus = cx.on_focus_lost(window, |_, window, cx| {
            cx.defer_in(window, |alone, window, cx| {
                alone.keyboard.focus(window, cx);
            });
        });
        Self {
            _focus: focus,
            request: cx.new(|cx| Request::new(shown, keyboard.clone(), (window, cx))),
            services,
            keyboard,
        }
    }

    fn show(
        &mut self,
        question: Arc<PendingApproval>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if self.request.read(cx).id() == question.id {
            return;
        }
        *self = Self::new((question, self.services.clone()), (window, cx));
        self.keyboard.focus(window, cx);
        cx.notify();
    }
}

impl Focusable for Alone {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.keyboard.clone()
    }
}

impl Render for Alone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        with_keys(window_surface(cx), &self.request)
            .track_focus(&self.keyboard)
            .key_context(CONTEXT)
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .child(self.request.clone())
    }
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(560.), px(400.)),
            cx,
        ))),
        window_min_size: Some(size(px(440.), px(300.))),
        is_minimizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some("Approval".into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    }
}

/// What the small window is about.
#[cfg(test)]
pub fn shown_alone(root: gpui::AnyView, cx: &App) -> Option<Entity<Request>> {
    let root = root.downcast::<Root>().ok()?;
    let alone = root.read(cx).view().clone().downcast::<Alone>().ok()?;
    Some(alone.read(cx).request.clone())
}
