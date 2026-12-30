//! Connects the agent programs on this Mac, by a change to their settings that the person agrees
//! to.

use std::time::Instant;

use datawicket_mcp::{Change, InstallError, Plan};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, Entity, FocusHandle, Focusable, ParentElement, Pixels,
    ScrollHandle, Styled, Task, Window, point, px,
};
use gpui_component::{WindowExt, dialog::DialogId};
use tokio::task::{JoinError, spawn_blocking};
use tokio_util::task::AbortOnDropHandle;

use super::{
    guard::Guard,
    installing::{Found, Installer, Planned, Question, Setup, Step},
    recipes::Program,
    t3_code,
};
use crate::{bridge::Bridge, main_window, sidebar::SavedConnections};

/// Lives as long as the app, because a change goes on when its window is closed.
pub struct Guide {
    setup: Setup,
    bridge: Bridge,
    changes: SavedConnections,
    pub(super) agents: Agents,
    pub(super) question: Option<Question>,
    pub(super) t3_code: Option<t3_code::Request>,
    /// How far the person has scrolled through the list.
    pub(super) scrolled: ScrollHandle,
    /// The same for the text that has its place.
    pub(super) read: ScrollHandle,
    /// Another text can take the place of the one that a click was meant to close.
    closing: Option<Guard>,
    shown: Option<(AnyWindowHandle, DialogId)>,
    /// The person quit while something could be lost, so the app quits after that.
    pub is_quitting: bool,
    focus: FocusHandle,
    /// Only the last look counts.
    _discovering: Task<()>,
}

pub(super) enum Agents {
    /// `datawicket-mcp` is missing.
    NoBridge,
    Looking,
    Found(Found),
    NotFound(String),
}

/// It fails when the work panics.
type Working<T> = AbortOnDropHandle<Result<Result<T, InstallError>, JoinError>>;

pub fn show(guide: &Entity<Guide>, (window, cx): (&mut Window, &mut App)) {
    guide.update(cx, Guide::start_again);
    let (shown, content) = (guide.clone(), guide.clone());
    let dialog = window.open_dialog(cx, move |dialog, _, cx| {
        let can_go = shown.read(cx).can_go();
        dialog
            .w(px(560.))
            .text_size(px(13.))
            .line_height(px(20.))
            .title("Add an agent")
            .close_button(can_go)
            .overlay_closable(can_go)
            // Return is for the button that has the keyboard.
            .keyboard(false)
            .child(content.clone())
    });
    guide.update(cx, |guide, _| {
        guide.shown = Some((window.window_handle(), dialog));
    });
    guide.focus_handle(cx).focus(window, cx);
}

/// Unless something would be lost. Then the guide says so, and the app quits after that.
pub fn quit(guide: &Entity<Guide>, cx: &mut App) {
    let can_go = guide.update(cx, |guide, cx| {
        guide.is_quitting = !guide.can_go();
        cx.notify();
        guide.can_go()
    });
    match can_go {
        true => (guide.read(cx).setup.quit)(cx),
        // Every main window shows the guide then. While it handles the key for this, it cannot be
        // brought to the front.
        false => cx.defer(main_window::open),
    }
}

impl Guide {
    pub fn new(
        setup: Setup,
        (bridge, changes): (&Bridge, &SavedConnections),
        cx: &Context<Self>,
    ) -> Self {
        Self {
            t3_code: t3_code::request(&setup.bridge),
            setup,
            bridge: bridge.clone(),
            changes: changes.clone(),
            agents: Agents::NoBridge,
            question: None,
            scrolled: ScrollHandle::new(),
            read: ScrollHandle::new(),
            closing: None,
            shown: None,
            is_quitting: false,
            focus: cx.focus_handle(),
            _discovering: Task::ready(()),
        }
    }

    /// Whether nothing is lost when the guide or the app is closed now. It can be the only place
    /// that still has what the settings of a program said.
    pub fn can_go(&self) -> bool {
        !self.has(|step| matches!(step, Step::Installing)) && !self.has_old_entry()
    }

    fn has_old_entry(&self) -> bool {
        self.has(|step| matches!(step, Step::NotPutBack { .. }))
    }

    pub(super) fn installers(&self) -> &[Installer] {
        match &self.agents {
            Agents::Found(found) => &found.installers,
            Agents::NoBridge | Agents::Looking | Agents::NotFound(_) => &[],
        }
    }

    fn has(&self, is_it: impl Fn(&Step) -> bool) -> bool {
        self.installers().iter().any(|it| is_it(&it.step))
    }

    fn start_again(&mut self, cx: &mut Context<Self>) {
        self.question = None;
        if self.has(Step::has_to_stay) {
            return;
        }
        self.agents = Agents::Looking;
        let setup = self.setup.clone();
        let looking = async move { spawn_blocking(move || setup.discover()).await };
        let looking: Working<Option<Found>> = self.bridge.run(looking);
        self._discovering = cx.spawn(async move |guide, cx| {
            let agents = match looking.await.flatten() {
                Ok(Ok(Some(found))) => Agents::Found(found),
                Ok(Ok(None)) => Agents::NoBridge,
                Ok(Err(error)) => Agents::NotFound(error.to_string()),
                Err(panic) => Agents::NotFound(panic.to_string()),
            };
            let shown = guide.update(cx, |guide, cx| {
                guide.agents = agents;
                cx.notify();
            });
            // The app may be quitting.
            shown.unwrap_or(());
        });
    }

    fn go_to(&mut self, (program, next): (&Program, Step), cx: &mut Context<Self>) {
        if let Agents::Found(found) = &mut self.agents {
            let mut installers = found.installers.iter_mut();
            if let Some(installer) = installers.find(|it| it.program == *program) {
                installer.step = next;
            }
        }
        cx.notify();
    }

    /// One press at a time, or the question about another one would take the place of what is
    /// shown.
    pub(super) fn can_look(&self) -> bool {
        self.question.is_none() && !self.has(Step::has_to_stay)
    }

    pub(super) fn not_connected(&self) -> Vec<Program> {
        let ready = self.installers().iter();
        let ready = ready.filter(|it| matches!(it.step, Step::Ready));
        ready.map(|it| it.program.clone()).collect()
    }

    /// Finds out what has to change, for the person to agree to.
    pub(super) fn look(
        &mut self,
        programs: Vec<Program>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if !self.can_look() {
            return;
        }
        // The question takes the place of the button.
        self.focus.focus(window, cx);
        for program in &programs {
            self.go_to((program, Step::Looking), cx);
        }
        let setup = self.setup.clone();
        let asked = programs.clone();
        let looking = async move { spawn_blocking(move || setup.plans(programs)).await };
        let looking: AbortOnDropHandle<Result<Option<Vec<Planned>>, JoinError>> =
            self.bridge.run(looking);
        cx.spawn(async move |guide, cx| {
            let found = looking.await.flatten();
            let now = cx.background_executor().now();
            let shown = guide.update(cx, |guide, cx| match found {
                Ok(Some(plans)) => guide.ask((plans, now), cx),
                Ok(None) => {
                    guide.agents = Agents::NoBridge;
                    cx.notify();
                }
                Err(panic) => guide.fail((&asked, &panic), cx),
            });
            // The app may be quitting.
            shown.unwrap_or(());
        })
        .detach();
    }

    fn fail(&mut self, (programs, panic): (&[Program], &JoinError), cx: &mut Context<Self>) {
        for program in programs {
            self.go_to((program, Step::Failed(panic.to_string())), cx);
        }
    }

    fn ask(&mut self, (plans, now): (Vec<Planned>, Instant), cx: &mut Context<Self>) {
        let mut changes = vec![];
        for (program, plan) in plans {
            let next = match plan {
                Ok(Plan::AlreadyInstalled) => Step::Connected,
                Ok(Plan::Change(change)) => {
                    changes.push((program.clone(), change));
                    Step::Ready
                }
                Err(error) => error.into(),
            };
            self.go_to((&program, next), cx);
        }
        self.question = (!changes.is_empty()).then(|| Question::new((changes, Guard::new(now))));
        self.read_from_the_top();
    }

    /// The person agreed to the changes that are shown.
    pub(super) fn install(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let now = cx.background_executor().now();
        let agreed = self
            .question
            .take_if(|question| question.guard.lets_through(now));
        let Some(question) = agreed else {
            return;
        };
        // The button is gone.
        self.focus.focus(window, cx);
        self.read_from_the_top();
        for (program, _) in &question.changes {
            self.go_to((program, Step::Installing), cx);
        }
        // Also when nobody looks at it any more.
        let guide = cx.entity();
        cx.spawn(async move |_, cx| {
            // In the order of the list, so that one that fails later never takes the place of what
            // the person is reading.
            for (program, change) in question.changes {
                let installing = guide.update(cx, |guide, _| guide.apply(change));
                let ended = installing.await.flatten();
                guide.update(cx, |guide, cx| guide.applied((&program, ended), cx));
                bring_back(&guide, cx);
            }
        })
        .detach();
    }

    fn apply(&self, change: Box<Change>) -> Working<()> {
        let installing = async { spawn_blocking(|| change.apply()).await };
        self.bridge.run(self.changes.track(installing))
    }

    fn applied(
        &mut self,
        (program, ended): (&Program, Result<Result<(), InstallError>, JoinError>),
        cx: &mut Context<Self>,
    ) {
        let next = match ended {
            Ok(Ok(())) => Step::Installed,
            Ok(Err(error)) => error.into(),
            Err(panic) => Step::Failed(panic.to_string()),
        };
        // The person has to see what failed.
        self.is_quitting &= matches!(next, Step::Installed | Step::NotPutBack { .. });
        if next.has_text() {
            self.closing = Some(Guard::new(cx.background_executor().now()));
        }
        self.go_to((program, next), cx);
        self.go_on_quitting(cx);
    }

    pub(super) fn read_on(&self, by: Pixels, cx: &mut Context<Self>) {
        let read = match self.question.is_some() || self.has(Step::has_text) {
            true => &self.read,
            false => &self.scrolled,
        };
        let to = (read.offset().y - by).clamp(-read.max_offset().y, px(0.));
        read.set_offset(point(px(0.), to));
        cx.notify();
    }

    fn read_from_the_top(&self) {
        self.read.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn change_nothing(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        self.focus.focus(window, cx);
        self.question = None;
        cx.notify();
    }

    /// Takes away what is shown for a program.
    pub(super) fn put_away(
        &mut self,
        program: &Program,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let now = cx.background_executor().now();
        if self
            .closing
            .as_mut()
            .is_some_and(|it| !it.lets_through(now))
        {
            return;
        }
        self.closing = Some(Guard::new(now));
        self.focus.focus(window, cx);
        self.read_from_the_top();
        self.go_to((program, Step::Ready), cx);
        self.go_on_quitting(cx);
    }

    fn go_on_quitting(&self, cx: &App) {
        if self.is_quitting && self.can_go() {
            (self.setup.quit)(cx);
        }
    }

    pub(super) fn close(&self, (window, cx): (&mut Window, &mut App)) {
        if let Some((_, dialog)) = self.shown.filter(|_| self.can_go()) {
            window.close_dialog_by_id(dialog, cx);
        }
    }
}

/// Opens a window for an old entry when its own was closed. Every new one shows it.
fn bring_back(guide: &Entity<Guide>, cx: &mut AsyncApp) {
    let shown = guide.read_with(cx, |guide, _| guide.shown.filter(|_| guide.has_old_entry()));
    if let Some((window, _)) = shown
        && window.update(cx, |_, _, _| ()).is_err()
    {
        cx.update(main_window::open);
    }
}

impl Focusable for Guide {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
