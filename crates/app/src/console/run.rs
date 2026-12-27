use std::{
    num::NonZeroU64,
    sync::Arc,
    time::{Duration, Instant},
};

use datawicket_core::{
    connection::ServerConnectionId,
    engine::{Engine, EngineError, Limits, Returns, RunEvent},
    operation::{Operation, Risk, Trait},
};
use datawicket_runtime::ConnectionError;
use gpui::{
    App, AppContext, AsyncWindowContext, Context, ListAlignment, ListState, SharedString,
    WeakEntity, Window, px,
};
use gpui_component::input::Rope;
use tokio_util::sync::CancellationToken;

use super::{
    AskError, Console, FORMATS, Page, Shown,
    access::{Access, Run, Write},
    problem::Problem,
    question::Question,
    results::{Ending, Results},
    runner::{Prepare, Prepared, Runner, Update},
    statement::{NoSource, Source, Wanted, find_source, line_at, word_at},
    underline::Failed,
    work::{Start, Work, WorkKind},
};
use crate::{
    complete::Stale,
    grid::{Grid, GridSetup, Nested},
    playground::Script,
};

pub const ROW_LIMIT: NonZeroU64 = NonZeroU64::new(1_000).unwrap();
/// A thousand rows can still hold a gigabyte.
const BYTE_LIMIT: NonZeroU64 = NonZeroU64::new(64 * 1024 * 1024).unwrap();
/// A person can cancel, so this only ends what everybody forgot.
pub const TIME_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

const FOR_THE_GRID: Limits = Limits {
    rows: ROW_LIMIT,
    bytes: Some(BYTE_LIMIT),
    time: TIME_LIMIT,
};

/// A script can loop for ever, and all it leaves is kept in memory.
pub const FOR_DOCUMENTS: Limits = Limits {
    rows: NonZeroU64::new(10_000).unwrap(),
    bytes: Some(BYTE_LIMIT),
    time: Duration::from_secs(30),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// What is selected, or else the statement under the cursor.
    Statement,
    Everything,
}

#[derive(Debug, Clone)]
pub struct Asked {
    wanted: Wanted,
    revision: u64,
}

/// Everything that was decided when somebody pressed Run.
struct Plan {
    engine: Arc<dyn Engine>,
    database: Option<String>,
    schema: Option<String>,
    wanted: Wanted,
    access: Access,
    question: Question,
    revision: u64,
    cancel: CancellationToken,
}

/// What was sent, and enough about its text to find a position in it.
struct Ran {
    source: Arc<String>,
    database: Option<String>,
    schema: Option<String>,
    returns: Returns,
    start: usize,
    revision: u64,
}

enum NotRun {
    /// Nothing to say about it.
    Declined,
    Problem(Problem),
}

impl From<Problem> for NotRun {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

impl From<AskError> for NotRun {
    fn from(error: AskError) -> Self {
        match Ending::from(error) {
            Ending::Failed(error) => Self::Problem(Problem::of_run(&error)),
            Ending::Cancelled | Ending::Finished(_) => Self::Declined,
        }
    }
}

impl Console {
    /// Cancels a run that is still going, and waits for its end if it may change data. An export
    /// can take minutes, so only Cancel ends one.
    pub fn run(&mut self, scope: Scope, (window, cx): (&mut Window, &mut Context<Self>)) {
        if self.work.as_ref().is_some_and(Work::is_export) {
            return;
        }
        let asked = self.asked(scope, cx);
        match self.work.as_mut().filter(|work| work.may_write()) {
            Some(work) => {
                work.make_way_for(asked);
                cx.notify();
            }
            None => self.run_asked(asked, (window, cx)),
        }
    }

    pub(super) fn run_asked(
        &mut self,
        asked: Asked,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let Some(plan) = self.plan(asked.clone(), cx) else {
            return;
        };
        self.end_work(cx);
        self.unstarted = Some(asked);
        let (access, cancel) = (plan.access, plan.cancel.clone());
        let steps = cx.spawn_in(window, async move |console, cx| {
            let ended = follow(&console, plan, cx).await;
            // The tab was closed.
            console
                .update_in(cx, |console, window, cx| {
                    console.end_run(ended, (window, cx))
                })
                .unwrap_or(());
        });
        let start = Start {
            kind: WorkKind::Run(access),
            cancel,
            steps,
        };
        self.work = Some(Work::start(start, cx));
        cx.notify();
    }

    fn asked(&self, scope: Scope, cx: &App) -> Asked {
        let editor = self.editor.read(cx);
        let wanted = match (scope, editor.selected_range()) {
            (Scope::Everything, _) => Wanted::Exactly(0..editor.text().len()),
            (Scope::Statement, selected) if selected.is_empty() => {
                Wanted::StatementAt(editor.cursor())
            }
            (Scope::Statement, selected) => Wanted::Exactly(selected),
        };
        Asked {
            wanted,
            revision: self.revision,
        }
    }

    /// What was asked for and has not started, unless the text is another one by now.
    pub(super) fn still_wanted(&self) -> Option<Asked> {
        let asked = self.unstarted.clone()?;
        (asked.revision == self.revision).then_some(asked)
    }

    fn plan(&self, asked: Asked, cx: &App) -> Option<Plan> {
        let link = self.link.as_ref()?;
        Some(Plan {
            engine: Arc::clone(&self.connection(cx)?.engine),
            // By name, or a changed connection could start it on another one than is shown.
            database: self.database(cx),
            schema: self.schema(cx),
            wanted: asked.wanted,
            access: link.access,
            question: Question::about((link.access, link.connection.writer.environment)),
            revision: asked.revision,
            cancel: link.runner.cancellation(),
        })
    }

    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(work) = &mut self.work {
            work.cancel();
            cx.notify();
        }
    }

    /// Makes room for other work, and leaves the results it gave on screen.
    pub(super) fn end_work(&mut self, cx: &mut App) {
        self.work = None;
        // A warning stays until something new has started.
        if !self.writes.may_still_happen() {
            self.problem = None;
        }
        self.unstarted = None;
        self.exported = None;
        if let Some(shown) = &mut self.shown
            && shown.finished.is_none()
        {
            shown.finished = Some(Instant::now());
            shown.results.ending.get_or_insert(Ending::Cancelled);
            if let Some(script) = &shown.script {
                script.end(cx);
                shown.page = shown.page_at_end();
            }
        }
    }

    fn take(
        &mut self,
        (update, ran): (Update, &Ran),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        match update {
            Update::Event(event) => self.take_event((event, ran), (window, cx)),
            Update::Failed(error) => self.shown_run(ran, cx).results.ending = Some(error.into()),
            Update::Ended(_) => {}
        }
        cx.notify();
    }

    fn take_event(
        &mut self,
        (event, ran): (RunEvent, &Ran),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.unstarted = None;
        if let RunEvent::Started { operation, .. } = &event {
            self.problem = None;
            self.writes.forget_unknown();
            if may_change_names((operation, ran.returns)) {
                self.stale = Stale::Everything;
            }
        }
        let (layout, documents_as) = (self.layout, self.documents_as);
        let shown = self.shown_run(ran, cx);
        if let RunEvent::Started { operation, on, .. } = &event {
            shown.on = *on;
            shown.may_have_changed |= !operation.is_plain_read();
        }
        let event = match &mut shown.script {
            Some(script) => script.take(event, (documents_as, cx)),
            None => Some(event),
        };
        let Some(event) = event else {
            return;
        };
        let new = shown.results.take(event);
        shown.list_new_notices();
        if shown.page == Page::Value(0) && shown.has_only_printed() {
            shown.page = Page::Notices;
        }
        let Some(new) = new else {
            return;
        };
        shown.grids.resize(shown.results.statements.len(), None);
        let grid = &mut shown.grids[new.statement];
        if let Some(columns) = new.columns {
            let setup = GridSetup {
                columns,
                formats: FORMATS,
                layout,
                nested: Nested::Written,
            };
            *grid = Some(cx.new(|cx| Grid::new(setup, window, cx)));
        }
        if let Some(grid) = grid {
            grid.update(cx, |grid, cx| grid.push(new.rows, cx));
        }
    }

    /// The results on screen stay there until a new run has something to show.
    fn shown_run(&mut self, ran: &Ran, cx: &mut App) -> &mut Shown {
        let before = self.shown.take_if(|shown| shown.finished.is_some());
        let link = self.link.as_ref();
        self.shown.get_or_insert_with(|| {
            let (script, page) = match ran.returns {
                Returns::Rows => (None, Page::Statement(0)),
                Returns::Documents => (Some(Script::new(cx)), Page::Value(0)),
            };
            Shown {
                connection: link.map(|link| link.connection.clone()),
                database: ran.database.clone(),
                schema: ran.schema.clone(),
                on: None,
                source: Arc::clone(&ran.source),
                script,
                results: Results::default(),
                may_have_changed: false,
                grids: vec![],
                notices: ListState::new(0, ListAlignment::Top, px(200.)),
                page,
                picked: before.and_then(|before| before.picked),
                failure: None,
                finished: None,
            }
        })
    }

    fn end_run(
        &mut self,
        ended: Result<(Ran, Option<Write>), NotRun>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let waiting = self.work.take().and_then(Work::into_next);
        self.refresh_names(cx);
        let (lost_transaction, next) = match ended {
            Ok((ran, write)) => self.finish((&ran, write, waiting), cx),
            Err(NotRun::Declined) => (false, waiting),
            Err(NotRun::Problem(problem)) => (self.say(problem), waiting),
        };
        match next {
            // It can be the commit, and starting it would hide the news.
            Some(_) if lost_transaction => {
                self.problem = self.problem.take().map(Problem::and_next_did_not_start);
            }
            Some(next) => self.run_asked(next, (window, cx)),
            None => {}
        }
        cx.notify();
    }

    pub(super) fn refresh_names(&mut self, cx: &mut App) {
        let stale = std::mem::replace(&mut self.stale, Stale::Usage);
        let Some(link) = &self.link else {
            return;
        };
        link.names.update(cx, |names, cx| names.refresh(stale, cx));
    }

    /// Gives back the run that waited if it may start. After a change it may not: it could change
    /// the same data again, and only the person can see what the first one did. Also gives what
    /// [`Self::tell`] does.
    fn finish(
        &mut self,
        (ran, write, mut waiting): (&Ran, Option<Write>, Option<Asked>),
        cx: &mut Context<Self>,
    ) -> (bool, Option<Asked>) {
        let shown = self.shown_run(ran, cx);
        let ending = shown.results.end();
        let may_have_changed =
            shown.may_have_changed || matches!(ending, Ending::Failed(AskError::NoAnswer));
        let held_up = waiting.take_if(|_| may_have_changed);
        let is_settled = match &ending {
            _ if !may_have_changed => true,
            Ending::Finished(_) => true,
            _ if held_up.is_some() => false,
            Ending::Cancelled => true,
            Ending::Failed(error) => !error.leaves_open(),
        };
        if let Some(write) = write.filter(|_| is_settled) {
            write.settle();
        }
        let refused = held_up.map(|_| Problem::next_did_not_start(&ending));
        let lost_transaction = self.show_ending((ran, ending), cx);
        if refused.is_some() {
            self.problem = refused;
        }
        (lost_transaction, waiting)
    }

    fn show_ending(&mut self, (ran, ending): (&Ran, Ending), cx: &mut Context<Self>) -> bool {
        let error = match ending {
            Ending::Finished(_) | Ending::Cancelled => None,
            Ending::Failed(error) => Some(error),
        };
        let locked = self
            .link
            .as_ref()
            .is_some_and(|link| link.connection.writer.read_only);
        let problem = error.as_ref().map(|error| match error {
            AskError::Connection(ConnectionError::Engine(EngineError::Refused(_))) if locked => {
                Problem::locked_connection()
            }
            AskError::Connection(_) | AskError::Moved | AskError::NoAnswer => {
                Problem::of_run(error)
            }
        });
        let may_have_changed = self.shown_run(ran, cx).may_have_changed;
        let said = problem.clone().map(|problem| match may_have_changed {
            true => problem,
            false => self.with_what_is_open(problem),
        });
        let lost_transaction = said.as_ref().is_some_and(|said| self.tell(said));
        let shown = self.shown_run(ran, cx);
        shown.finished = Some(Instant::now());
        if let Some(script) = &shown.script {
            script.end(cx);
            shown.failure.clone_from(&said);
        }
        shown.page = shown.page_at_end();
        if shown.script.is_none() && said.is_some() {
            self.problem = said;
        }
        if let (Some(error), Some(problem)) = (error, problem) {
            self.underline_failed((&error, ran, &problem.message), cx);
        }
        self.redraw_in_a_minute(cx);
        lost_transaction
    }

    /// "Ran just now" does not stay true.
    fn redraw_in_a_minute(&self, cx: &Context<Self>) {
        cx.spawn(async move |console, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            // The tab was closed.
            console.update(cx, |_, cx| cx.notify()).unwrap_or(());
        })
        .detach();
    }

    fn underline_failed(
        &mut self,
        (error, ran, message): (&AskError, &Ran, &SharedString),
        cx: &mut Context<Self>,
    ) {
        let AskError::Connection(ConnectionError::Engine(EngineError::Query {
            position: Some(position),
            ..
        })) = error
        else {
            return;
        };
        // The position only means something in the text that ran.
        if self.revision != ran.revision {
            return;
        }
        let text = self.text(cx);
        let range = match ran.returns {
            Returns::Rows => word_at(text, ran.start + position),
            Returns::Documents => line_at(text, ran.start + position),
        };
        self.failed = range.map(|range| Failed {
            range,
            message: message.clone(),
        });
        self.underline(cx);
    }
}

/// Whether other tables, columns or functions may be there after this ran.
fn may_change_names((operation, returns): (&Operation, Returns)) -> bool {
    let has = |it: Trait| operation.traits.contains(&it);
    let changes = operation.risk > Risk::Read;
    match returns {
        Returns::Rows => {
            operation.risk == Risk::High
                || has(Trait::ChangesSchema)
                || changes && has(Trait::HiddenEffects)
        }
        // The first document that is written makes a collection.
        Returns::Documents => changes,
    }
}

async fn follow(
    console: &WeakEntity<Console>,
    plan: Plan,
    cx: &mut AsyncWindowContext,
) -> Result<(Ran, Option<Write>), NotRun> {
    let cancel = plan.cancel.clone();
    let (source, on) = cancel
        .run_until_cancelled(agree_on_source((console, &plan), cx))
        .await
        .ok_or(NotRun::Declined)??;
    let returns = plan.engine.descriptor().returns;
    let ran = Ran {
        source: Arc::clone(&source.text),
        database: plan.database.clone(),
        schema: plan.schema.clone(),
        returns,
        start: source.start,
        revision: plan.revision,
    };
    let mut updates = with_runner(console, cx, |runner| {
        let run = Run {
            source: source.text,
            database: plan.database,
            schema: plan.schema,
            on,
            limits: match returns {
                Returns::Rows => FOR_THE_GRID,
                Returns::Documents => FOR_DOCUMENTS,
            },
            cancel: plan.cancel,
        };
        runner.run(plan.access, run)
    })?;
    while let Some(update) = updates.recv().await {
        if let Update::Ended(write) = update {
            return Ok((ran, Some(write)));
        }
        console
            .update_in(cx, |console, window, cx| {
                console.take((update, &ran), (window, cx));
            })
            .or(Err(NotRun::Declined))?;
    }
    Ok((ran, None))
}

async fn agree_on_source(
    (console, plan): (&WeakEntity<Console>, &Plan),
    cx: &mut AsyncWindowContext,
) -> Result<(Source, Option<ServerConnectionId>), NotRun> {
    let source = find((console, plan), cx).await?;
    let on = match plan.question {
        Question::None => None,
        Question::BeforeChanges => {
            let prepare = Prepare {
                source: Arc::clone(&source.text),
                schema: plan.schema.clone(),
                cancel: plan.cancel.clone(),
            };
            ask((console, prepare), cx).await?
        }
    };
    Ok((source, on))
}

async fn find(
    (console, plan): (&WeakEntity<Console>, &Plan),
    cx: &mut AsyncWindowContext,
) -> Result<Source, NotRun> {
    let text = unchanged_text((console, plan), cx)?;
    let (engine, wanted) = (Arc::clone(&plan.engine), plan.wanted.clone());
    let found = cx
        .background_spawn(async move { find_source(engine.as_ref(), &text, wanted) })
        .await;
    unchanged_text((console, plan), cx)?;
    found.map_err(|nothing| match nothing {
        NoSource::Blank => NotRun::Declined,
        NoSource::TooLong => Problem::too_long().into(),
    })
}

/// What is wanted is a range, which may not exist in any other text.
fn unchanged_text(
    (console, plan): (&WeakEntity<Console>, &Plan),
    cx: &AsyncWindowContext,
) -> Result<Rope, NotRun> {
    console
        .read_with(cx, |console, cx| {
            (console.revision == plan.revision).then(|| console.text(cx).clone())
        })
        .or(Err(NotRun::Declined))?
        .ok_or_else(|| Problem::text_changed().into())
}

fn with_runner<T>(
    console: &WeakEntity<Console>,
    cx: &AsyncWindowContext,
    use_runner: impl FnOnce(&Runner) -> T,
) -> Result<T, NotRun> {
    console
        .read_with(cx, |console, _| {
            Some(use_runner(&console.link.as_ref()?.runner))
        })
        .ok()
        .flatten()
        .ok_or(NotRun::Declined)
}

/// A courtesy. The gate decides again when the statement runs. Gives back where that has to be.
async fn ask(
    (console, prepare): (&WeakEntity<Console>, Prepare),
    cx: &mut AsyncWindowContext,
) -> Result<Option<ServerConnectionId>, NotRun> {
    let Prepared { dangers, on } = with_runner(console, cx, |runner| runner.prepare(prepare))?
        .await
        .or(Err(AskError::NoAnswer))??;
    let Some(dangers) = dangers else {
        return Ok(on);
    };
    let mut agreed = console
        .update_in(cx, |console, window, cx| console.ask(dangers, (window, cx)))
        .or(Err(NotRun::Declined))?;
    agreed.recv().await.ok_or(NotRun::Declined)?;
    console
        .update(cx, |console, _| {
            if let Some(work) = &mut console.work {
                work.go_on();
            }
        })
        .or(Err(NotRun::Declined))?;
    Ok(on)
}
