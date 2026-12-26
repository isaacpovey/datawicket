//! One search over everything the app knows, and its commands.

mod commands;
mod known_names;
mod names;
mod ranking;
mod search;
mod sources;
#[cfg(test)]
mod tests;
mod view;
mod ways;

use std::{sync::Arc, time::Instant};

use datawicket_core::connection::ConnectionId;
use datawicket_store::{History, SavedQueryId};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};

use self::{
    commands::{Command, FoundCommand},
    search::{Found, search},
    sources::{Collected, Runs},
};
pub use self::{
    known_names::{
        FetchedNames, KnownNames, NameSource, NotFetched, SchemaChanged, has_same_names,
    },
    ranking::Kind,
    search::{Detail, Item, Label, OpenAs, OpenFound, Target},
};
use crate::{
    alert::{self, Afterwards},
    console::SHOWN_AFTER,
    error::AppError,
    search_list::{Cursor, Step},
    services::Services,
};

/// Limits the search to commands.
const COMMAND_MARK: char = '>';

pub struct Palette {
    services: Services,
    look_for: LookFor,
    commands: Vec<Command>,
    runs: Runs,
    sources: Arc<search::Sources>,
    input: Entity<InputState>,
    shown: Shown,
    cursor: Cursor<RowId>,
    searching: Task<()>,
    opened: Instant,
    _loading_runs: Task<()>,
    _progress: Task<()>,
    _subscriptions: [Subscription; 4],
}

/// Stays the same when the row gets another name.
#[derive(Debug, PartialEq)]
enum RowId {
    /// A column opens its table, so its own name tells them apart.
    Found(Target, Option<SharedString>),
    Command(SharedString),
}

pub enum LookFor {
    Everything {
        /// The other ones than the one in front.
        tabs: Vec<Item>,
        /// The connection of the tab in front.
        current: Option<ConnectionId>,
    },
    ConnectionFor(SavedQueryId),
}

enum Shown {
    /// The first search has not ended.
    Nothing,
    Found(Vec<Found>),
    Commands(Vec<FoundCommand>),
}

/// Why there are no rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blank {
    /// To say anything.
    TooEarly,
    /// The names that were saved are still being read.
    Loading,
    NoConnections,
    NothingFound,
    NoCommand,
}

impl Found {
    fn id(&self) -> RowId {
        RowId::Found(self.target.clone(), self.column.clone())
    }
}

impl FoundCommand {
    fn id(&self) -> RowId {
        RowId::Command(self.command.name.clone())
    }
}

pub enum PaletteEvent {
    Open(OpenFound),
    /// Answers [`LookFor::ConnectionFor`].
    OpenOn(SavedQueryId, ConnectionId),
    Run(Command),
    Leave,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    /// `keyboard` is what commands act on.
    pub fn new(
        (look_for, keyboard): (LookFor, &FocusHandle),
        services: Services,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let words = match look_for {
            LookFor::Everything { .. } => "Search or jump to",
            LookFor::ConnectionFor(_) => "Open on which connection?",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(words));
        let typing = cx.subscribe_in(
            &input,
            window,
            |palette, _, event, window, cx| match event {
                InputEvent::Change => palette.typed(cx),
                // The keyboard went elsewhere. When another app has it, it comes back.
                InputEvent::Blur if window.is_window_active() => cx.emit(PaletteEvent::Leave),
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        let mut palette = Self {
            commands: commands::available_in(keyboard, (window, cx)),
            _subscriptions: [
                typing,
                cx.observe(&services.known, |palette, _, cx| palette.collect(cx)),
                cx.observe(&services.names, |palette, _, cx| palette.collect(cx)),
                cx.observe(&services.queries, |palette, _, cx| palette.collect(cx)),
            ],
            opened: Instant::now(),
            _loading_runs: load_runs(&services, cx),
            _progress: cx.spawn(async |palette, cx| {
                cx.background_executor().timer(SHOWN_AFTER).await;
                palette.update(cx, |_, cx| cx.notify()).unwrap_or(());
            }),
            services,
            look_for,
            runs: Runs::default(),
            sources: Arc::default(),
            input,
            shown: Shown::Nothing,
            cursor: Cursor::default(),
            searching: Task::ready(()),
        };
        palette.collect(cx);
        palette
    }

    fn collect(&mut self, cx: &mut Context<Self>) {
        let collected = Collected {
            services: &self.services,
            look_for: &self.look_for,
            runs: &self.runs,
        };
        self.sources = Arc::new(collected.sources(cx));
        self.search(cx);
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.cursor.start_over();
        self.search(cx);
    }

    /// The results before stay on screen until the new ones are there, which is sooner than the
    /// next frame.
    fn search(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value();
        if let (LookFor::Everything { .. }, Some(words)) =
            (&self.look_for, typed.strip_prefix(COMMAND_MARK))
        {
            self.searching = Task::ready(());
            return self.show(Shown::Commands(commands::find(&self.commands, words)), cx);
        }
        let sources = Arc::clone(&self.sources);
        let found = cx.background_spawn(async move { search(&sources, &typed) });
        self.searching = cx.spawn(async move |palette, cx| {
            let found = Shown::Found(found.await);
            palette
                .update(cx, |palette, cx| palette.show(found, cx))
                .unwrap_or(());
        });
    }

    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.cursor.list(match &shown {
            Shown::Nothing => Vec::new(),
            Shown::Found(found) => found.iter().map(Found::id).collect(),
            Shown::Commands(commands) => commands.iter().map(FoundCommand::id).collect(),
        });
        self.shown = shown;
        cx.notify();
    }

    fn blank(&self, cx: &App) -> Blank {
        let has_connections = !self.services.known.read(cx).tree.is_empty();
        match &self.shown {
            Shown::Nothing => Blank::TooEarly,
            Shown::Commands(_) => Blank::NoCommand,
            Shown::Found(_) if !has_connections => Blank::NoConnections,
            Shown::Found(_) if !self.waits_for_names(cx) => Blank::NothingFound,
            Shown::Found(_) if self.opened.elapsed() < SHOWN_AFTER => Blank::TooEarly,
            Shown::Found(_) => Blank::Loading,
        }
    }

    fn waits_for_names(&self, cx: &App) -> bool {
        match self.look_for {
            LookFor::Everything { .. } => self.services.names.read(cx).is_reading(),
            LookFor::ConnectionFor(_) => false,
        }
    }

    fn rows(&self) -> usize {
        match &self.shown {
            Shown::Nothing => 0,
            Shown::Found(found) => found.len(),
            Shown::Commands(commands) => commands.len(),
        }
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.cursor.step(step);
        cx.notify();
    }

    fn choose(&mut self, position: usize, cx: &mut Context<Self>) {
        self.cursor.select(position);
        self.open_selected(OpenAs::Usual, cx);
    }

    fn open_selected(&self, open_as: OpenAs, cx: &mut Context<Self>) {
        let Some(position) = self.cursor.selected() else {
            return;
        };
        match (&self.shown, open_as) {
            (Shown::Nothing, _) | (Shown::Commands(_), OpenAs::Console | OpenAs::Structure) => {}
            (Shown::Commands(commands), OpenAs::Usual) => {
                if let Some(found) = commands.get(position) {
                    cx.emit(PaletteEvent::Run(found.command.clone()));
                }
            }
            (Shown::Found(found), _) => {
                if let Some(found) = found.get(position) {
                    self.open((&found.target, open_as), cx);
                }
            }
        }
    }

    fn open(&self, (target, open_as): (&Target, OpenAs), cx: &mut Context<Self>) {
        if !self.ways(target).iter().any(|way| way.open_as == open_as) {
            return;
        }
        cx.emit(match (&self.look_for, target) {
            (LookFor::ConnectionFor(query), Target::Connection(connection)) => {
                PaletteEvent::OpenOn(*query, *connection)
            }
            (LookFor::Everything { .. } | LookFor::ConnectionFor(_), target) => {
                PaletteEvent::Open(OpenFound {
                    target: target.clone(),
                    open_as,
                })
            }
        });
    }
}

fn load_runs(services: &Services, cx: &Context<Palette>) -> Task<()> {
    let history = History::new(services.store.clone());
    let loading = services
        .bridge
        .run(async move { history.list_yours().await.map(|runs| Runs::new(&runs)) });
    cx.spawn(async move |palette, cx| {
        let loaded = loading.await.map_err(AppError::BackgroundWork);
        match loaded.and_then(|it| it.map_err(AppError::HistoryNotRead)) {
            Ok(runs) => palette
                .update(cx, |palette, cx| {
                    palette.runs = runs;
                    palette.collect(cx);
                })
                .unwrap_or(()),
            Err(error) => cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx)),
        }
    })
}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}
