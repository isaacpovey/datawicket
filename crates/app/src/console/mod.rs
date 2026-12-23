//! A tab with a SQL editor and what the last run gave back.

mod access;
mod export;
mod insert;
mod problem;
mod question;
mod result_view;
mod results;
mod run;
mod runner;
mod save_rows;
mod statement;
#[cfg(test)]
mod tests;
mod view;
mod words;
mod work;

use std::time::Instant;

use datawicket_core::{
    connection::{ConnectionId, Environment, TabId},
    engine::Language,
};
use datawicket_runtime::{ConnectionState, Owner, SessionKey};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ListState,
    Subscription, Task, Window,
};
use gpui_component::{
    input::{EditorState, InputEvent, Rope},
    resizable::ResizableState,
};
use tokio::sync::watch;

pub use self::export::Exports;
use self::{
    access::Access,
    insert::SqlInsert,
    problem::Problem,
    results::Results,
    runner::{Runner, RunnerSetup},
    work::Work,
};
use crate::{
    grid::{Csv, Formats, Grid, Json, Layout, TabSeparated},
    services::{KnownConnection, KnownConnections, Services},
    shell::SavedTab,
};

/// For copying and for files.
const FORMATS: Formats = &[&TabSeparated, &Csv, &Json, &SqlInsert];

pub struct Console {
    tab: TabId,
    services: Services,
    editor: Entity<EditorState>,
    /// Goes up with every edit.
    revision: u64,
    link: Option<Link>,
    work: Option<Work>,
    shown: Option<Shown>,
    problem: Option<Problem>,
    /// Said beside the result until the next run.
    exported: Option<String>,
    layout: Layout,
    split: Entity<ResizableState>,
    _subscriptions: [Subscription; 2],
}

/// What the console holds of the connection it is on.
struct Link {
    connection: ConnectionId,
    choice: Option<AccessChoice>,
    runner: Runner,
    state: watch::Receiver<ConnectionState>,
    _changes: [Task<()>; 2],
}

/// Goes away when the tab moves to another connection, or the connection to another environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AccessChoice {
    environment: Environment,
    access: Access,
}

/// The results of the last run that got an answer.
struct Shown {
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

/// The text or the connection is another one now.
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
        let mut console = Self {
            tab: saved.id,
            services,
            editor,
            revision: 0,
            link: None,
            work: None,
            shown: None,
            problem: None,
            exported: None,
            layout: Layout::Table,
            split: cx.new(|_| ResizableState::default()),
            _subscriptions: [edits, known],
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
        self.services.known.read(cx).find(link.connection)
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
        let Some(link) = &mut self.link else {
            return cx.notify();
        };
        match known.read(cx).find(link.connection) {
            Some(connection) => {
                link.choice
                    .take_if(|choice| choice.environment != connection.environment);
            }
            None => {
                self.link = None;
                self.end_work();
                cx.emit(ContentChanged);
            }
        }
        cx.notify();
    }

    /// Ends what the tab has open on the connection it was on.
    fn switch_to(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if self
            .link
            .as_ref()
            .is_some_and(|link| link.connection == connection)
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
    fn connect_to(&mut self, connection: ConnectionId, cx: &Context<Self>) {
        if self.services.known.read(cx).find(connection).is_none() {
            return;
        }
        let key = SessionKey {
            connection,
            owner: Owner::Person,
        };
        let connections = &self.services.connections;
        let state = connections.state(key);
        let setup = RunnerSetup {
            connections: connections.clone(),
            exports: self.services.exports.clone(),
            key,
            tab: self.tab,
        };
        let runner = Runner::start(&self.services.bridge, setup);
        self.link = Some(Link {
            connection,
            choice: None,
            _changes: [
                redraw_on_change(state.clone(), cx),
                redraw_on_change(runner.user.clone(), cx),
            ],
            runner,
            state,
        });
    }

    fn access(&self, cx: &App) -> Option<Access> {
        let environment = self.connection(cx)?.environment;
        let choice = self.link.as_ref()?.choice;
        let chosen = choice.filter(|choice| choice.environment == environment);
        Some(chosen.map_or(Access::at_first(environment), |choice| choice.access))
    }

    fn toggle_access(&mut self, cx: &mut Context<Self>) {
        let (Some(access), Some(connection)) = (self.access(cx), self.connection(cx)) else {
            return;
        };
        let choice = AccessChoice {
            environment: connection.environment,
            access: access.toggled(),
        };
        if let Some(link) = &mut self.link {
            link.choice = Some(choice);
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
