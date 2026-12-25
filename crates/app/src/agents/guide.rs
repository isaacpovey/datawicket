//! Connects an agent program, by hand or by a change to its settings that the person agrees to.

use datawicket_mcp::{InstallError, Plan};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Context, Entity, FocusHandle, Focusable, ParentElement, Pixels,
    ScrollHandle, Styled, Window, px,
};
use gpui_component::{WindowExt, dialog::DialogId};
use tokio::task::{JoinError, spawn_blocking};
use tokio_util::task::AbortOnDropHandle;

use super::{
    guard::Guard,
    installing::{Installer, Setup, Step},
    recipes::{Program, recipes},
};
use crate::{bridge::Bridge, main_window, sidebar::SavedConnections};

/// Lives as long as the app, because a change goes on when its window is closed.
pub struct Guide {
    setup: Setup,
    bridge: Bridge,
    changes: SavedConnections,
    /// `None` when `datawicket-mcp` is missing.
    pub(super) installers: Option<[Installer; 3]>,
    shown: Option<(AnyWindowHandle, DialogId)>,
    /// The person quit while something could be lost, so the app quits after that.
    pub(super) is_quitting: bool,
    focus: FocusHandle,
}

/// It fails when the work panics.
type Working<T> = AbortOnDropHandle<Result<Result<T, InstallError>, JoinError>>;

pub fn show(guide: &Entity<Guide>, (window, cx): (&mut Window, &mut App)) {
    guide.update(cx, |guide, _| guide.start_again());
    let (shown, content) = (guide.clone(), guide.clone());
    let dialog = window.open_dialog(cx, move |dialog, _, cx| {
        let can_go = shown.read(cx).can_go();
        dialog
            .w(px(560.))
            .text_size(px(13.))
            .line_height(px(20.))
            .title("Connect an agent")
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
            setup,
            bridge: bridge.clone(),
            changes: changes.clone(),
            installers: None,
            shown: None,
            is_quitting: false,
            focus: cx.focus_handle(),
        }
    }

    /// Whether nothing is lost when the guide or the app is closed now. It can be the only place
    /// that still has what the settings of a program said.
    pub fn can_go(&self) -> bool {
        !self.has(|step| matches!(step, Step::Installing | Step::NotPutBack { .. }))
    }

    fn has(&self, is_it: impl Fn(&Step) -> bool) -> bool {
        let mut installers = self.installers.iter().flatten();
        installers.any(|installer| is_it(&installer.step))
    }

    fn start_again(&mut self) {
        let bridge = &self.setup.bridge;
        let is_shown = bridge.is_file() || self.has(Step::has_to_stay);
        let recipes = recipes(bridge).filter(|_| is_shown);
        let mut before = self.installers.take().into_iter().flatten();
        self.installers = recipes.map(|recipes| {
            recipes.map(|recipe| {
                let step = before.next().map(|installer| installer.step);
                Installer {
                    recipe,
                    step: step.filter(Step::has_to_stay).unwrap_or(Step::Ready),
                    read: ScrollHandle::new(),
                }
            })
        });
    }

    fn step(&mut self, program: Program) -> Option<&mut Step> {
        let mut installers = self.installers.iter_mut().flatten();
        let installer = installers.find(|it| it.recipe.program == program);
        installer.map(|installer| &mut installer.step)
    }

    fn go_to(&mut self, (program, next): (Program, Step), cx: &mut Context<Self>) {
        if let Some(step) = self.step(program) {
            *step = next;
        }
        cx.notify();
    }

    /// One at a time, or the question about another one would take the place of what is shown.
    pub(super) fn can_look(&self) -> bool {
        !self.has(Step::has_to_stay)
    }

    /// Finds out what has to change, for the person to agree to.
    pub(super) fn look(&mut self, program: Program, cx: &mut Context<Self>) {
        if !self.can_look() {
            return;
        }
        if !self.setup.bridge.is_file() {
            self.start_again();
            return cx.notify();
        }
        self.go_to((program, Step::Looking), cx);
        let setup = self.setup.clone();
        let looking = async move { spawn_blocking(move || setup.install(program).plan()).await };
        let looking: Working<Plan> = self.bridge.run(looking);
        cx.spawn(async move |guide, cx| {
            let found = looking.await.flatten();
            let now = cx.background_executor().now();
            let next = match found {
                Ok(Ok(Plan::AlreadyInstalled)) => Step::AlreadyInstalled,
                Ok(Ok(Plan::Change(change))) => Step::Asks {
                    change,
                    guard: Guard::new(now),
                },
                Ok(Err(error)) => error.into(),
                Err(panic) => Step::Failed(panic.to_string()),
            };
            let shown = guide.update(cx, |guide, cx| guide.go_to((program, next), cx));
            // The app may be quitting.
            shown.unwrap_or(());
        })
        .detach();
    }

    /// The person agreed to the change that is shown.
    pub(super) fn install(
        &mut self,
        program: Program,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let now = cx.background_executor().now();
        let agreed = self.step(program).and_then(|step| step.agree(now));
        let Some(change) = agreed else {
            return;
        };
        // The button is gone.
        self.focus.focus(window, cx);
        cx.notify();
        let installing = async { spawn_blocking(|| change.apply()).await };
        let installing: Working<()> = self.bridge.run(self.changes.track(installing));
        // Also when nobody looks at it any more.
        let guide = cx.entity();
        cx.spawn(async move |_, cx| {
            let next = match installing.await.flatten() {
                Ok(Ok(())) => Step::Installed,
                Ok(Err(error)) => error.into(),
                Err(panic) => Step::Failed(panic.to_string()),
            };
            guide.update(cx, |guide, cx| {
                // The person has to see what failed.
                guide.is_quitting &= matches!(next, Step::Installed | Step::NotPutBack { .. });
                guide.go_to((program, next), cx);
                guide.go_on_quitting(cx);
            });
            bring_back(&guide, cx);
        })
        .detach();
    }

    pub(super) fn read_on(&self, by: Pixels, cx: &mut Context<Self>) {
        let installers = self.installers.iter().flatten();
        for installer in installers.filter(|it| it.step.is_question()) {
            installer.read_on(by);
        }
        cx.notify();
    }

    /// Takes away what is shown for a program.
    pub(super) fn put_away(
        &mut self,
        program: Program,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.focus.focus(window, cx);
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
    let shown = guide.read_with(cx, |guide, _| guide.shown.filter(|_| !guide.can_go()));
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
