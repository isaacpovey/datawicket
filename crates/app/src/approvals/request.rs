use std::{sync::Arc, time::Duration};

use datawicket_access::Levels;
use datawicket_runtime::{Answer, ConsentId, Outcome, PendingApproval, QuestionId, Verdict};
use datawicket_ui::ConnectionFace;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, FocusHandle, Focusable, ListAlignment,
    ListOffset, ListState, Pixels, Subscription, Task, Window, px,
};
use gpui_component::{
    WindowExt,
    input::{InputEvent, InputState},
};

use super::{
    count_down,
    ending::Ending,
    parts::{OperationText, Part, parts, parts_at_the_end},
    source_view::{End, Reading, Scrolled, SourceView},
    waiting::Waiting,
    words,
};
use crate::{
    agents::{GrantScope, Presses, sheet_in},
    alert::{self, Afterwards},
    error::AppError,
    search_list::Step,
    services::Services,
};

/// As much as goes back to the agent.
const LONGEST_NOTE: usize = 1_000;
const DRAWN_BELOW: Pixels = px(200.);

/// Where a request is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Page,
    SmallWindow,
}

/// One question and what came of it. A new one is made for each question, so nothing that was
/// pressed, typed or scrolled for one counts for another.
pub struct Request {
    pub(super) services: Services,
    pub(super) question: Arc<PendingApproval>,
    pub(super) place: Place,
    pub(super) stage: Stage,
    pub(super) source: Entity<SourceView>,
    pub(super) note: Entity<InputState>,
    /// Why the last answer did not count.
    pub(super) trouble: Option<String>,
    /// From top to bottom, and where that is scrolled to.
    pub(super) parts: Vec<Part>,
    pub(super) list: ListState,
    /// Of each operation. They stay the same for as long as the question does.
    pub(super) texts: Vec<OperationText>,
    /// What surrounds it can have the keyboard.
    pub(super) keyboard: FocusHandle,
    presses: Presses,
    seen: Seen,
    /// Whether a dialog lay over it when it was drawn last.
    is_covered: bool,
    /// While it waits in the small window. The page has one clock for all it shows.
    _clock: Option<Task<()>>,
    _ready: Task<()>,
    _ending: Task<()>,
    _changes: [Subscription; 8],
}

/// What the person reads before answering. The source is a part of the question.
#[derive(PartialEq)]
struct Seen {
    question: Arc<PendingApproval>,
    source: Reading,
    connection: Option<ConnectionFace>,
    levels: Option<Levels>,
    grant: Option<GrantScope>,
    /// Lies over it, here or in a window of its own, and can leave by itself.
    sheet: Option<ConsentId>,
}

pub(super) enum Stage {
    Waiting,
    /// The answer is on its way.
    Answering,
    /// It does not wait any more, and nobody knows yet what came of it.
    NotWaiting,
    Ended(Ending),
}

/// What the person can choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    RunOnce,
    AllowForAnHour,
    Reject,
}

impl Request {
    pub fn new(
        (question, place, services): (Arc<PendingApproval>, Place, Services),
        keyboard: FocusHandle,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let engine = services.engines.find(&question.request.connection.engine);
        let language = engine.map(|engine| engine.descriptor().language);
        let source = question.request.source.clone();
        let source = cx.new(|cx| SourceView::new((source, language), cx));
        let note =
            cx.new(|cx| InputState::new(window, cx).placeholder("Tell the agent why (optional)"));
        let changes = [
            cx.observe(&services.waiting, |request, waiting, cx| {
                request.follow(&waiting, cx);
            }),
            cx.observe(&services.agents, |request, _, cx| request.look_again(cx)),
            cx.observe(&services.known, |request, _, cx| request.look_again(cx)),
            cx.observe(&services.asking, |request, _, cx| request.look_again(cx)),
            cx.observe(&source, |request, _, cx| request.look_again(cx)),
            cx.subscribe(&note, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe_window_activation(window, |request, window, cx| {
                if window.is_window_active() {
                    request.start_guard(cx);
                }
            }),
            follow_keys(window.window_handle(), cx),
        ];
        let seen = Seen::now((&question, &source, &services), cx);
        let parts = parts((&question, place));
        let mut request = Self {
            _ending: Self::wait_for_ending((&question, &services), (window, cx)),
            list: ListState::new(parts.len(), ListAlignment::Top, DRAWN_BELOW),
            parts,
            texts: question.operations.iter().map(OperationText::of).collect(),
            services,
            question,
            place,
            stage: Stage::Waiting,
            source,
            note,
            trouble: None,
            keyboard,
            presses: Presses::new(cx.background_executor().now()),
            seen,
            is_covered: false,
            _clock: match place {
                Place::Page => None,
                Place::SmallWindow => Some(count_down(cx)),
            },
            _ready: Task::ready(()),
            _changes: changes,
        };
        request.show_when_ready(cx);
        request
    }

    fn wait_for_ending(
        (question, services): (&PendingApproval, &Services),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Task<()> {
        let (broker, id) = (services.broker.clone(), question.request.id);
        let ending = services
            .bridge
            .run(async move { broker.finished(id).await });
        cx.spawn_in(window, async move |request, cx| {
            let outcome = ending.await.map_err(AppError::BackgroundWork);
            let shown = request.update_in(cx, |request, window, cx| match outcome {
                Ok(outcome) => request.end(outcome.as_ref(), (window, cx)),
                Err(error) => alert::show(error, Afterwards::KeepRunning, cx),
            });
            // The window may be closed by now.
            shown.unwrap_or(());
        })
    }

    pub fn id(&self) -> QuestionId {
        self.question.id
    }

    fn end(&mut self, outcome: Option<&Outcome>, (window, cx): (&mut Window, &mut Context<Self>)) {
        self.stage = Stage::Ended(Ending::new(outcome, (window, cx)));
        self.trouble = None;
        self.show_parts(parts_at_the_end());
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    fn follow(&mut self, waiting: &Entity<Waiting>, cx: &mut Context<Self>) {
        match (waiting.read(cx).find(self.question.id), &self.stage) {
            (Some(latest), _) if Arc::ptr_eq(latest, &self.question) => {}
            (Some(latest), _) => {
                self.question = Arc::clone(latest);
                self.show_parts(parts((&self.question, self.place)));
            }
            (None, stage) => {
                if matches!(stage, Stage::Waiting) {
                    self.stage = Stage::NotWaiting;
                }
                self._clock = None;
            }
        }
        self.look_again(cx);
    }

    /// What stays in front keeps its place on the screen.
    fn show_parts(&mut self, parts: Vec<Part>) {
        let same = self.parts.iter().zip(&parts);
        let same = same.take_while(|(before, now)| before == now).count();
        if same < self.parts.len().max(parts.len()) {
            self.list.splice(same..self.parts.len(), parts.len() - same);
            self.parts = parts;
        }
    }

    /// A dialog can close by itself, under a click that was meant for it.
    pub(super) fn look_above(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let is_covered = window.has_active_dialog(cx);
        if self.is_covered != is_covered {
            self.is_covered = is_covered;
            self.start_guard(cx);
        }
    }

    /// Whatever changes on the screen, a key or click can have been meant for how it was before.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let seen = Seen::now((&self.question, &self.source, &self.services), cx);
        if seen != self.seen {
            self.seen = seen;
            self.start_guard(cx);
        }
        cx.notify();
    }

    /// The same request, when its run came to something that nobody approved yet.
    pub(super) fn asked_again(&self, cx: &App) -> Option<QuestionId> {
        let waiting = self.services.waiting.read(cx);
        let mut others = waiting.questions();
        let again = others
            .find(|it| it.request.id == self.question.request.id && it.id != self.question.id);
        again.map(|it| it.id)
    }

    pub(super) fn levels(&self, cx: &App) -> Option<Levels> {
        levels_of((&self.question, &self.services), cx)
    }

    pub(super) fn face(&self) -> Option<&ConnectionFace> {
        self.seen.connection.as_ref()
    }

    fn note_text(&self, cx: &App) -> Option<String> {
        let note = self.note.read(cx).value();
        let note = note.trim();
        (!note.is_empty()).then(|| note.to_owned())
    }

    /// How many characters the note has too many.
    pub(super) fn too_long_by(&self, cx: &App) -> usize {
        let note = self.note_text(cx).unwrap_or_default();
        note.chars().count().saturating_sub(LONGEST_NOTE)
    }

    pub(super) fn can(&self, choice: Choice, cx: &App) -> bool {
        let is_open = matches!(self.stage, Stage::Waiting)
            && self.presses.looks_open(cx.background_executor().now());
        let is_read = self.source.read(cx).end() == End::Seen;
        is_open
            && match choice {
                Choice::RunOnce => is_read,
                Choice::AllowForAnHour => is_read && self.for_an_hour().is_some(),
                Choice::Reject => self.too_long_by(cx) == 0,
            }
    }

    pub(super) fn for_an_hour(&self) -> Option<&'static str> {
        words::for_an_hour((self.question.risk, self.seen.grant))
    }

    /// For a key or a click.
    pub(super) fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if !self.can(choice, cx) || !self.presses.answers() {
            return self.show_when_ready(cx);
        }
        let verdict = match choice {
            Choice::RunOnce => Verdict::RunOnce,
            Choice::AllowForAnHour => Verdict::AllowChangesForAnHour,
            Choice::Reject => Verdict::Reject {
                note: self.note_text(cx),
            },
        };
        self.answer(verdict, cx);
    }

    /// In the note, the same keys are for the text.
    pub(super) fn choose_by_key(
        &mut self,
        choice: Choice,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if !self.is_in_note((window, cx)) {
            self.choose(choice, cx);
        }
    }

    pub fn is_in_note(&self, (window, cx): (&Window, &App)) -> bool {
        self.note.focus_handle(cx).is_focused(window)
    }

    fn answer(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        self.stage = Stage::Answering;
        self.trouble = None;
        let broker = self.services.broker.clone();
        let answer = Answer {
            question: self.question.id,
            verdict,
        };
        // Quitting waits for it.
        let saved = &self.services.saved;
        let deciding = saved.track(async move { broker.decide(answer).await });
        let deciding = self.services.bridge.run(deciding);
        cx.spawn(async move |request, cx| {
            let decided = deciding.await.map_err(AppError::BackgroundWork);
            let decided = decided.and_then(|it| it.map_err(AppError::RequestNotAnswered));
            let Err(error) = decided else {
                return request.update(cx, Self::answered).unwrap_or(());
            };
            let message = error.to_string();
            let shown = request.update(cx, |request, cx| request.not_answered(message, cx));
            if shown.is_err() {
                cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn answered(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Answering) {
            self.stage = Stage::NotWaiting;
            cx.notify();
        }
    }

    fn not_answered(&mut self, why: String, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Ended(_)) {
            return;
        }
        self.trouble = Some(why);
        self.stage = match self.services.waiting.read(cx).find(self.question.id) {
            Some(_) => Stage::Waiting,
            None => Stage::NotWaiting,
        };
        self.start_guard(cx);
    }

    pub(super) fn press(&mut self, cx: &mut Context<Self>) {
        self.presses.press(cx.background_executor().now());
        self.show_when_ready(cx);
    }

    /// Also when it comes back to the front, because to the person it appears only then.
    pub(super) fn start_guard(&mut self, cx: &mut Context<Self>) {
        self.presses = Presses::new(cx.background_executor().now());
        self.show_when_ready(cx);
    }

    /// Then shows the buttons as available.
    fn show_when_ready(&mut self, cx: &mut Context<Self>) {
        self._ready = cx.spawn(async move |request, cx| {
            // An error means that the request is gone.
            while let Ok(left) = request.update(cx, Self::time_until_ready)
                && !left.is_zero()
            {
                cx.background_executor().timer(left).await;
            }
        });
        cx.notify();
    }

    fn time_until_ready(&mut self, cx: &mut Context<Self>) -> Duration {
        let left = self.presses.left(cx.background_executor().now());
        if left.is_zero() {
            cx.notify();
        }
        left
    }

    /// A long source scrolls by itself while it is in view.
    pub(super) fn scroll_by(&mut self, step: Step, cx: &mut Context<Self>) {
        let view = self.list.viewport_bounds();
        let source = self.parts.iter().position(|part| *part == Part::Source);
        let source = source.and_then(|index| self.list.bounds_for_item(index));
        let hidden = source.map(|source| match step {
            Step::Previous => view.top() - source.top(),
            Step::Next => source.bottom() - view.bottom(),
        });
        let page = view.size.height * 0.8;
        let distance = match hidden {
            Some(hidden) if hidden >= px(1.) => page.min(hidden),
            Some(_) => match self.source.update(cx, |source, cx| source.scroll(step, cx)) {
                Scrolled::Some => return,
                Scrolled::Not => page,
            },
            None => page,
        };
        self.list.scroll_by(match step {
            Step::Previous => -distance,
            Step::Next => distance,
        });
        cx.notify();
    }
}

impl Seen {
    fn now(
        (question, source, services): (&Arc<PendingApproval>, &Entity<SourceView>, &Services),
        cx: &App,
    ) -> Self {
        let known = services.known.read(cx);
        let known = known.find(question.request.connection.id);
        Self {
            question: Arc::clone(question),
            source: source.read(cx).reading(),
            connection: known.map(|it| it.face.clone()),
            levels: levels_of((question, services), cx),
            grant: services
                .agents
                .read(cx)
                .read()
                .ok()
                .and_then(|access| access.grant_scope(&question.request.connection)),
            sheet: sheet_in((services, cx)),
        }
    }
}

fn levels_of((question, services): (&PendingApproval, &Services), cx: &App) -> Option<Levels> {
    let access = services.agents.read(cx).read().ok()?;
    let levels = access.levels_of(question.request.connection.id)?;
    Some(levels.that_apply())
}

/// Also those that something else acts on, and those that do nothing.
fn follow_keys(window: AnyWindowHandle, cx: &mut Context<Request>) -> Subscription {
    let request = cx.weak_entity();
    cx.intercept_keystrokes(move |_, pressed_in, cx| {
        if pressed_in.window_handle() == window {
            // An error means that the request is gone.
            request.update(cx, Request::press).unwrap_or(());
        }
    })
}
