//! A tab with a SQL editor and what the last run gave back.

mod access;
mod export;
mod insert;
mod open_table;
mod problem;
mod question;
mod result_view;
mod results;
mod run;
mod run_error;
mod runner;
mod save_rows;
mod statement;
#[cfg(test)]
mod tests;
mod view;
mod words;
mod work;
mod workers;

use std::time::Instant;

use datawicket_core::{
    connection::{Connection, ConnectionId},
    engine::Language,
};
use datawicket_runtime::ConnectionState;
use datawicket_store::{QueryName, SavedQueries, SavedQuery, SavedQueryId};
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
    access::is_same_place,
    open_table::OpenQuery,
    problem::sentence,
    statement::SEARCHED_BYTES,
    words::{count, one_line, time_since, time_taken},
    work::SHOWN_AFTER,
    workers::Workers,
};
use self::{
    access::{Access, Writes},
    insert::SqlInsert,
    problem::Problem,
    results::Results,
    runner::{Runner, session_key},
    work::Work,
};
use crate::{
    complete::{Completion, Names, OpenTable, Stale},
    error::AppError,
    grid::{Csv, Formats, Grid, Json, Layout, TabSeparated},
    saved::{KnownQueries, Reason, ask_for_name},
    services::{KnownConnection, KnownConnections, Services},
    shell::SavedTab,
};

/// For copying and for files.
const FORMATS: Formats = &[&TabSeparated, &Csv, &Json, &SqlInsert];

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
    /// Said beside the result until the next run.
    exported: Option<String>,
    layout: Layout,
    split: Entity<ResizableState>,
    /// What the runs since the last look at the names may have changed.
    stale: Stale,
    _subscriptions: [Subscription; 5],
    _writes_changed: Task<()>,
}

/// What the console holds of the connection it is on.
struct Link {
    /// As it was when the tab came to it. Another place gets another link.
    connection: Connection,
    access: Access,
    runner: Runner,
    state: watch::Receiver<ConnectionState>,
    names: Entity<Names>,
    _changes: [Task<()>; 2],
}

/// The results of the last run that got an answer.
struct Shown {
    /// Where they came from.
    connection: Option<Connection>,
    results: Results,
    /// One for each statement. `None` when it returned no rows.
    grids: Vec<Option<Entity<Grid>>>,
    notices: ListState,
    page: Page,
    /// Set once the run has ended.
    finished: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Statement(usize),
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
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .folding(false)
                .indent_guides(false)
                .soft_wrap(false)
                .default_value(saved.text.to_string())
        });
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
            console.open_table(table.clone(), cx);
        });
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
            exported: None,
            layout: Layout::Table,
            split: cx.new(|_| ResizableState::default()),
            _subscriptions: [edits, known, queries, suggestions, tables],
        };
        if let Some(connection) = saved.connection {
            console.connect_to(connection, cx);
        }
        console
    }

    pub fn text<'a>(&self, cx: &'a App) -> &'a Rope {
        self.editor.read(cx).text()
    }

    pub fn connection<'a>(&self, cx: &'a App) -> Option<&'a KnownConnection> {
        let link = self.link.as_ref()?;
        self.services.known.read(cx).find(link.connection.id)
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
        let now = (self.text(cx).to_string(), OffsetDateTime::now_utc());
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
        let id = link.connection.id;
        match known.read(cx).find(id) {
            Some(now) if is_same_place(&link.connection, &now.saved) => {}
            Some(_) => {
                let was_working = self.work.is_some();
                self.end_work();
                self.connect_to(id, cx);
                self.problem = was_working.then(Problem::connection_changed);
            }
            None => {
                self.link = None;
                self.completion
                    .update(cx, |completion, cx| completion.suggest_from(None, cx));
                self.end_work();
                cx.emit(ContentChanged);
            }
        }
    }

    /// Ends what the tab has open on the connection it was on.
    fn switch_to(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if self
            .link
            .as_ref()
            .is_some_and(|link| link.connection.id == connection)
        {
            return;
        }
        self.work = None;
        self.shown = None;
        self.problem = None;
        self.exported = None;
        self.connect_to(connection, cx);
        cx.emit(ContentChanged);
        cx.notify();
    }

    /// Nothing is opened before the first run.
    fn connect_to(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(known) = self.services.known.read(cx).find(connection) else {
            return;
        };
        let connection = known.saved.clone();
        let runner = Runner::start(&self.services, connection.clone(), self.writes.clone());
        let state = self.services.connections.state(session_key(&connection));
        let suggested = &self.services.suggested;
        let names = suggested.update(cx, |all, cx| all.on(&connection, cx));
        self.stale = Stale::Usage;
        self.completion.update(cx, |completion, cx| {
            completion.suggest_from(Some(names.clone()), cx);
        });
        self.link = Some(Link {
            access: Access::at_first(connection.environment),
            connection,
            _changes: [
                redraw_on_change(state.clone(), cx),
                redraw_on_change(runner.user.clone(), cx),
            ],
            runner,
            state,
            names,
        });
    }

    fn access(&self) -> Option<Access> {
        Some(self.link.as_ref()?.access)
    }

    /// Writes were taken away, and one that was sent before may still be changing data.
    fn is_stopping_writes(&self) -> bool {
        self.access() == Some(Access::ReadOnly) && self.writes.are_running()
    }

    fn toggle_access(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &mut self.link else {
            return;
        };
        link.access = link.access.toggled();
        if link.access == Access::ReadOnly
            && let Some(work) = &self.work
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
            Page::Notices => None,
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
            cx.notify();
        }
    }
}

fn redraw_on_change<T: 'static>(mut value: watch::Receiver<T>, cx: &Context<Console>) -> Task<()> {
    cx.spawn(async move |console, cx| {
        while value.changed().await.is_ok() && console.update(cx, |_, cx| cx.notify()).is_ok() {}
    })
}

/// The connection a new tab starts on when there is nothing to choose.
pub fn only_connection(known: &KnownConnections) -> Option<ConnectionId> {
    let mut connections = known.using(Language::Sql);
    let first = connections.next()?;
    connections.next().is_none().then_some(first.id)
}

impl Focusable for Console {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}
