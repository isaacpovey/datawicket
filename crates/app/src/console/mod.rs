//! A tab with an editor and what the last run gave back.

mod access;
mod aws;
mod database;
mod export;
mod file_text;
mod insert;
mod pages;
mod problem;
mod question;
mod result_view;
mod results;
mod run;
mod run_error;
mod runner;
mod save_rows;
mod schema;
mod script_view;
mod statement;
#[cfg(test)]
mod tests;
mod underline;
mod view;
mod words;
mod work;
mod workers;

use std::{collections::HashMap, sync::Arc, time::Instant};

use datawicket_core::{
    catalog::ObjectRef,
    connection::{ConnectionId, ServerConnectionId, TabId},
    engine::{Language, Returns},
};
use datawicket_runtime::{ConnectionSettings, ConnectionState, SessionKey};
use datawicket_store::{EditedQuery, QueryName, SavedQueries, SavedQuery, SavedQueryId};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ListState,
    Subscription, Task, Window,
};
use gpui_component::{
    input::{EditorState, InputEvent, Rope},
    resizable::ResizableState,
};
use time::OffsetDateTime;
use tokio::sync::watch;

#[cfg(test)]
pub use self::run::Scope;
pub use self::{
    access::Access,
    problem::{sentence, with_capital},
    question::danger_of,
    statement::SEARCHED_BYTES,
    view::line_numbers,
    words::{count, grouped, one_line, short_count, size, time_since, time_taken},
    work::SHOWN_AFTER,
    workers::Workers,
};
use self::{
    access::Writes,
    database::Place,
    insert::SqlInsert,
    problem::Problem,
    results::Results,
    run::Asked,
    runner::{Runner, session_key},
    underline::Failed,
    work::Work,
};
use crate::{
    complete::{Completion, HintsChanged, Names, OpenTable, Stale},
    error::AppError,
    grid::{Csv, Formats, Grid, Json, Layout, TabSeparated},
    palette::{OpenAs, OpenFound, Target},
    playground::{Layout as DocumentsAs, Script},
    saved::{KnownQueries, Reason, ask_for_name},
    services::{KnownConnection, KnownConnections, Services},
    shell::SavedTab,
};

/// For copying and for files.
const FORMATS: Formats = &[&TabSeparated, &Csv, &Json, &SqlInsert];

impl EventEmitter<OpenFound> for Console {}

pub struct Console {
    services: Services,
    editor: Entity<EditorState>,
    completion: Entity<Completion>,
    /// Goes up with every edit.
    revision: u64,
    /// The one it is a copy of. Gone from the list once somebody deletes it.
    saved_query: Option<SavedQueryId>,
    /// Becomes the saved query once it is in the list.
    being_added: Option<SavedQueryId>,
    link: Option<Link>,
    /// Outlives the link, because a write can still be stopping on the connection before.
    writes: Writes,
    work: Option<Work>,
    shown: Option<Shown>,
    problem: Option<Problem>,
    /// What the last run was to be, while nothing of it has started.
    unstarted: Option<Asked>,
    failed: Option<Failed>,
    /// Said beside the result until the next run.
    exported: Option<String>,
    layout: Layout,
    /// Of what scripts leave.
    documents_as: DocumentsAs,
    split: Entity<ResizableState>,
    /// What the runs since the last look at the names may have changed.
    stale: Stale,
    _subscriptions: [Subscription; 7],
    _writes_changed: Task<()>,
}

/// What the console holds of the connection it is on.
struct Link {
    /// As it was when the tab came to it. Another place gets another link.
    connection: ConnectionSettings,
    /// Where a run starts out. `None` leaves it to the connection.
    database: Option<String>,
    /// Where a name without a schema is looked for. `None` leaves it to the server.
    schema: Option<String>,
    /// The names on the server, as far as they were read.
    places: HashMap<Place, Vec<String>>,
    access: Access,
    runner: Runner,
    state: watch::Receiver<ConnectionState>,
    names: Entity<Names>,
    _changes: [Task<()>; 2],
}

impl Link {
    fn tab(&self) -> (SessionKey, TabId) {
        (session_key(&self.connection.writer), self.runner.tab)
    }
}

/// The results of the last run that got an answer.
struct Shown {
    /// Where they came from.
    connection: Option<ConnectionSettings>,
    database: Option<String>,
    schema: Option<String>,
    on: Option<ServerConnectionId>,
    source: Arc<String>,
    /// Only when a script ran.
    script: Option<Script>,
    results: Results,
    /// Whether anything started that is more than a plain read.
    may_have_changed: bool,
    /// One for each statement. `None` when it returned no rows.
    grids: Vec<Option<Entity<Grid>>>,
    notices: ListState,
    page: Page,
    /// The page of a script that somebody picked, which the next run opens again.
    picked: Option<Picked>,
    /// Why a script stopped.
    failure: Option<Problem>,
    /// Set once the run has ended.
    finished: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Statement(usize),
    /// What a script left under one name.
    Value(usize),
    Notices,
    Errors,
}

/// A run can leave its values in another order than the one before.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Picked {
    Value(String),
    Notices,
}

/// The text, the connection or the saved query is another one now.
pub struct ContentChanged;

impl EventEmitter<ContentChanged> for Console {}

impl Console {
    pub fn new(
        saved: &SavedTab,
        services: Services,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let editor = cx.new(|cx| editor_with(&saved.text, (window, cx)));
        let edits = cx.subscribe(&editor, |console, _, event: &InputEvent, cx| match event {
            InputEvent::Change => console.text_changed(cx),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let known = cx.observe(&services.known, |console, known, cx| {
            console.follow_connections(&known, cx);
        });
        let queries = cx.observe(&services.queries, |console, queries, cx| {
            console.follow_queries(&queries, cx);
        });
        let completion = cx.new(|cx| Completion::new(editor.clone(), cx));
        let suggestions = cx.observe(&completion, |_, _, cx| cx.notify());
        let tables = cx.subscribe(&completion, |console, _, OpenTable(table), cx| {
            console.open_table(table, cx);
        });
        let hints = cx.subscribe(&completion, |console, _, _: &HintsChanged, cx| {
            console.underline(cx);
        });
        let closed = cx.on_release(Self::clear);
        let writes = Writes::default();
        let mut console = Self {
            services,
            editor,
            completion,
            stale: Stale::Usage,
            revision: 0,
            saved_query: saved.saved_query,
            being_added: None,
            link: None,
            _writes_changed: redraw_on_change(writes.changes(), cx),
            writes,
            work: None,
            shown: None,
            problem: None,
            unstarted: None,
            failed: None,
            exported: None,
            layout: Layout::Table,
            documents_as: DocumentsAs::Tree,
            split: cx.new(|_| ResizableState::default()),
            _subscriptions: [edits, known, queries, suggestions, tables, hints, closed],
        };
        if let Some(connection) = saved.connection {
            let place = (saved.database.clone(), saved.schema.clone());
            console.connect_to((connection, place), cx);
        }
        console
    }

    fn open_table(&self, table: &ObjectRef, cx: &mut Context<Self>) {
        if let Some(link) = &self.link {
            cx.emit(OpenFound {
                target: Target::Object(link.connection.writer.id, table.clone()),
                open_as: OpenAs::Usual,
            });
        }
    }

    pub fn text<'a>(&self, cx: &'a App) -> &'a Rope {
        self.editor.read(cx).text()
    }

    pub fn connection<'a>(&self, cx: &'a App) -> Option<&'a KnownConnection> {
        let link = self.link.as_ref()?;
        self.services.known.read(cx).find(link.connection.writer.id)
    }

    fn saved_query<'a>(&self, cx: &'a App) -> Option<&'a SavedQuery> {
        self.services.queries.read(cx).find(self.saved_query?)
    }

    /// Asks for a name the first time.
    fn save(&self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.saved_query(cx).map(|query| query.id);
        if let Some(id) = self.being_added.or(saved) {
            return self.save_source(id, cx);
        }
        let name = QueryName {
            name: String::new(),
            connection: self.connection(cx).map(|it| it.id),
        };
        let console = cx.entity();
        let add = move |name, cx: &mut App| console.update(cx, |it, cx| it.add_query(name, cx));
        ask_for_name((name, Reason::New, add), &self.services, (window, cx));
    }

    fn save_source(&self, id: SavedQueryId, cx: &App) {
        let queries = SavedQueries::new(self.services.store.clone());
        let now = EditedQuery {
            source: self.text(cx).to_string(),
            connection: self.connection(cx).map(|it| it.id),
            database: self.database(cx),
            updated_at: OffsetDateTime::now_utc(),
        };
        let work = async move {
            let saved = queries.save_source(id, now).await;
            saved.map_err(AppError::QueriesNotChanged)
        };
        self.services.change(work, cx);
    }

    fn add_query(&mut self, QueryName { name, connection }: QueryName, cx: &mut Context<Self>) {
        let query = SavedQuery {
            id: SavedQueryId::generate(),
            connection,
            database: connection.and(self.database(cx)),
            name,
            source: self.text(cx).to_string(),
            updated_at: OffsetDateTime::now_utc(),
        };
        self.being_added = Some(query.id);
        cx.emit(ContentChanged);
        let queries = SavedQueries::new(self.services.store.clone());
        let work = async move {
            let added = queries.add(query).await;
            added.map_err(AppError::QueriesNotChanged)
        };
        let console = cx.weak_entity();
        let when_failed = move |cx: &mut App| {
            // The tab may be closed by now.
            console
                .update(cx, |console, cx| {
                    console.being_added = None;
                    cx.emit(ContentChanged);
                })
                .unwrap_or(());
        };
        self.services.change_or((work, when_failed), cx);
    }

    fn follow_queries(&mut self, queries: &Entity<KnownQueries>, cx: &mut Context<Self>) {
        let is_listed = |id: &mut SavedQueryId| queries.read(cx).find(*id).is_some();
        if let Some(id) = self.being_added.take_if(is_listed) {
            self.saved_query = Some(id);
            cx.emit(ContentChanged);
        }
        cx.notify();
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.failed = None;
        self.editor.update(cx, |editor, _| {
            if let Some(diagnostics) = editor.diagnostics_mut() {
                diagnostics.clear();
            }
        });
        cx.emit(ContentChanged);
        cx.notify();
    }

    fn follow_connections(&mut self, known: &Entity<KnownConnections>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(link) = &self.link else {
            return;
        };
        let id = link.connection.writer.id;
        let known = known.read(cx);
        match known.find(id) {
            Some(now)
                if link
                    .connection
                    .is_same_place(&known.tree.settings(&now.saved)) => {}
            Some(_) => {
                let changed = Problem::connection_changed();
                // The run can have ended because of this change before it was known here
                let both = changed.clone().and_transaction_left();
                let left = Problem::transaction_left();
                let is_said = |one: &Problem| self.problem.as_ref() == Some(one);
                let was_stopped = self.work.is_some() || is_said(&changed) || is_said(&both);
                let connections = &self.services.connections;
                let had_transaction = connections.may_have_a_transaction(link.tab())
                    || [&left, &both, &both.clone().may_still_change_data()]
                        .into_iter()
                        .any(is_said);
                self.clear(cx);
                self.connect_to((id, (None, None)), cx);
                cx.emit(ContentChanged);
                // What an earlier change of the settings stopped may still be going, too.
                let is_worth_saying = was_stopped || self.writes.may_still_happen();
                match (is_worth_saying, had_transaction) {
                    (true, true) => self.say(both),
                    (true, false) => self.say(changed),
                    (false, true) => self.say(left),
                    (false, false) => false,
                };
            }
            None => {
                self.link = None;
                self.completion
                    .update(cx, |completion, cx| completion.suggest_from(None, cx));
                self.clear(cx);
                cx.emit(ContentChanged);
                self.warn_of_connection_left();
            }
        }
    }

    /// Ends what the tab has open on the connection it was on.
    fn switch_to(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if self
            .link
            .as_ref()
            .is_some_and(|link| link.connection.writer.id == connection)
        {
            return;
        }
        self.clear(cx);
        self.connect_to((connection, (None, None)), cx);
        cx.emit(ContentChanged);
        self.warn_of_connection_left();
        cx.notify();
    }

    /// Nothing from one server may stand below the name of another. Nobody hears how a run ends that
    /// is left behind, so what it may have changed by now is announced here.
    fn clear(&mut self, cx: &mut App) {
        self.work = None;
        if self.stale == Stale::Everything {
            self.refresh_names(cx);
        }
        self.shown = None;
        self.problem = None;
        self.unstarted = None;
        self.exported = None;
    }

    /// Nothing is opened before the first run.
    fn connect_to(
        &mut self,
        (connection, (database, schema)): (ConnectionId, (Option<String>, Option<String>)),
        cx: &mut Context<Self>,
    ) {
        let Some(known) = self.services.known.read(cx).find(connection) else {
            return;
        };
        let connection = self.services.known.read(cx).tree.settings(&known.saved);
        let language = known.engine.descriptor().language;
        self.editor.update(cx, |editor, cx| {
            editor.set_highlighter(highlighter(language), cx)
        });
        let runner = Runner::start(&self.services, connection.clone(), self.writes.clone());
        let state = self
            .services
            .connections
            .state(session_key(&connection.writer));
        let names = self.suggest_on((&connection, language, schema.clone()), cx);
        self.stale = Stale::Usage;
        self.link = Some(Link {
            access: Access::ReadOnly,
            connection,
            database,
            schema,
            places: HashMap::new(),
            _changes: [
                redraw_on_change(state.clone(), cx),
                redraw_on_change(runner.user.clone(), cx),
            ],
            runner,
            state,
            names,
        });
        self.suggest_in_database(cx);
    }

    fn returns(&self, cx: &App) -> Returns {
        self.connection(cx)
            .map_or(Returns::Rows, |it| it.engine.descriptor().returns)
    }

    fn access(&self) -> Option<Access> {
        Some(self.link.as_ref()?.access)
    }

    /// Writes were taken away, and one that was sent before may still be changing data.
    fn is_stopping_writes(&self) -> bool {
        self.access() == Some(Access::ReadOnly) && self.writes.are_running()
    }

    /// Takes the place of what was said before, but not of what a run left open. Gives what
    /// [`Self::tell`] does.
    fn say(&mut self, problem: Problem) -> bool {
        let lost_transaction = self.tell(&problem);
        self.problem = Some(self.with_what_is_open(problem));
        lost_transaction
    }

    /// For every problem that comes on screen, because a tab that may have lost a transaction is
    /// refused until then. Gives back whether this was the news of that.
    fn tell(&self, problem: &Problem) -> bool {
        let link = self.link.as_ref();
        link.filter(|_| problem.is_connection_gone)
            .is_some_and(|link| self.services.connections.was_told(link.tab()))
    }

    fn with_what_is_open(&self, problem: Problem) -> Problem {
        match self.writes.may_still_happen() {
            true => problem.may_still_change_data(),
            false => problem,
        }
    }

    fn warn_of_connection_left(&mut self) {
        let is_worth_saying = self.writes.may_still_happen();
        self.problem = is_worth_saying.then(Problem::connection_left);
    }

    fn toggle_access(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &mut self.link else {
            return;
        };
        if link.connection.writer.read_only {
            return;
        }
        link.access = link.access.toggled();
        self.unstarted = None;
        if link.access == Access::ReadOnly
            && let Some(work) = &mut self.work
            && work.may_write()
        {
            work.cancel();
        }
        cx.notify();
    }

    fn grid(&self) -> Option<&Entity<Grid>> {
        let shown = self.shown.as_ref()?;
        match shown.page {
            Page::Statement(position) => shown.grids.get(position)?.as_ref(),
            Page::Value(_) | Page::Notices | Page::Errors => None,
        }
    }

    fn show_as(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.layout = layout;
        let grids = self.shown.iter().flat_map(|shown| &shown.grids).flatten();
        for grid in grids {
            grid.update(cx, |grid, cx| grid.show_as(layout, cx));
        }
        cx.notify();
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.shown {
            shown.page = page;
            shown.picked = shown.pick();
            cx.notify();
        }
    }
}

fn editor_with(text: &Rope, (window, cx): (&mut Window, &mut Context<EditorState>)) -> EditorState {
    EditorState::new(window, cx)
        .language(highlighter(Language::Sql))
        .folding(false)
        .indent_guides(false)
        .soft_wrap(false)
        .default_value(text.to_string())
}

/// The name of a grammar in the editor.
pub fn highlighter(language: Language) -> &'static str {
    match language {
        Language::Sql => "sql",
        Language::JavaScript => "javascript",
    }
}

fn redraw_on_change<T: 'static>(mut value: watch::Receiver<T>, cx: &Context<Console>) -> Task<()> {
    cx.spawn(async move |console, cx| {
        while value.changed().await.is_ok() && console.update(cx, |_, cx| cx.notify()).is_ok() {}
    })
}

/// The connection a new tab starts on when there is nothing to choose.
pub fn only_connection(known: &KnownConnections) -> Option<ConnectionId> {
    match known.all() {
        [only] => Some(only.id),
        _ => None,
    }
}

impl Focusable for Console {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}
