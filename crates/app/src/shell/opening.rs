//! Everything that opens a tab, and the search it can come from.

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{ConnectionId, TabId},
    engine::DatabaseChoice,
};
use datawicket_store::{History, HistoryId, SavedQueryId};
use gpui::{
    App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
    Subscription, Window,
};

use super::{
    OpenTab, Purpose, Shell,
    layout::{SavedTab, TabKind},
    pages::{Page, open_page},
    view::{OpenView, open_form},
};
use crate::{
    actions::{
        CloseTab, CloseWindow, GoToConnections, GoToTab, Minimize, NewConnection, NewFolder,
        NewQuery, SearchOrJump, ShowDetails, ShowHistory, ShowSavedQueries, ShowSettings,
        ToggleDetails, ToggleSidebar, Zoom,
    },
    alert::{self, Afterwards},
    connection_form::Subject,
    console::only_connection,
    error::AppError,
    palette::{
        Detail, Item, Kind, Label, LookFor, OpenAs, OpenFound, Palette, PaletteEvent, Target,
    },
    sidebar::SidebarEvent,
    structure::{self, Structure},
};

/// The search over everything, above the tabs.
pub struct OpenPalette {
    pub palette: Entity<Palette>,
    /// What had the keyboard before.
    came_from: FocusHandle,
    _events: Subscription,
}

impl Shell {
    pub(super) fn with_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|shell, _: &NewQuery, window, cx| shell.open_query(window, cx)))
            .on_action(cx.listener(|shell, _: &SearchOrJump, window, cx| {
                shell.search_or_leave(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ShowHistory, window, cx| {
                shell.open_page(Page::History, (window, cx));
            }))
            .on_action(cx.listener(|shell, _: &ShowSavedQueries, window, cx| {
                shell.open_page(Page::SavedQueries, (window, cx));
            }))
            .on_action(cx.listener(|shell, _: &ShowSettings, window, cx| {
                shell.open_page(Page::Settings, (window, cx));
            }))
            .on_action(cx.listener(|shell, _: &NewConnection, window, cx| {
                let folder = shell.connections.read(cx).folder_for_new(cx);
                shell.open_form(Subject::New(folder), (window, cx));
            }))
            .on_action(cx.listener(|shell, _: &NewFolder, window, cx| {
                shell.go_to_connections(window, cx);
                shell.connections.update(cx, |sidebar, cx| {
                    let parent = sidebar.folder_for_new(cx);
                    sidebar.new_folder(parent, cx);
                });
            }))
            .on_action(cx.listener(|shell, _: &GoToConnections, window, cx| {
                shell.go_to_connections(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &CloseTab, window, cx| shell.close_tab(window, cx)))
            .on_action(cx.listener(|shell, tab: &GoToTab, window, cx| {
                shell.tabs.activate(tab.0);
                shell.show_active_tab(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleSidebar, window, cx| {
                shell.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleDetails, window, cx| {
                shell.toggle_details(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ShowDetails, window, cx| {
                if !shell.details.is_shown() {
                    shell.toggle_details(window, cx);
                }
            }))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
    }

    fn open_tab(&mut self, saved: &SavedTab, (window, cx): (&mut Window, &mut Context<Self>)) {
        let tab = OpenTab::new(saved, &self.services, (window, cx));
        self.tabs.open(tab);
        self.show_active_tab(window, cx);
    }

    /// On the connection of the tab in front, or the only one there is.
    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = SavedTab {
            connection: self
                .tabs
                .active()
                .and_then(|tab| tab.view.content(cx).connection)
                .or_else(|| only_connection(self.services.known.read(cx))),
            ..SavedTab::new(TabKind::Console)
        };
        self.open_tab(&query, (window, cx));
    }

    pub(super) fn follow_sidebar(
        &mut self,
        event: &SidebarEvent,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        match event {
            SidebarEvent::OpenForm(subject) => self.open_form(*subject, (window, cx)),
            SidebarEvent::OpenStructure(connection, object) => {
                self.open_structure((*connection, object), (window, cx));
            }
            SidebarEvent::Folded => self.save(window, cx),
        }
    }

    fn open_form(&mut self, subject: Subject, (window, cx): (&mut Window, &mut Context<Self>)) {
        let purpose = Purpose::Form(subject);
        let open = self.tabs.iter().position(|tab| tab.purpose == purpose);
        match (subject, open) {
            (Subject::Saved(_), Some(position)) => self.tabs.activate(position),
            (Subject::New(_), _) | (Subject::Saved(_), None) => {
                let id = TabId::generate();
                let Some(form) = open_form((subject, id), &self.services, (window, cx)) else {
                    return;
                };
                let tab = OpenTab::showing(form, (id, purpose), (window, cx));
                self.tabs.open(tab);
            }
        }
        self.show_active_tab(window, cx);
    }

    /// Closes the form and lists what is in its connection.
    pub(super) fn finish_form(
        &mut self,
        (tab, connection): (TabId, ConnectionId),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let position = self.tabs.iter().position(|open| open.id == tab);
        if let Some(position) = position {
            self.tabs.close(position);
        }
        self.show_active_tab(window, cx);
        self.go_to_connections(window, cx);
        self.connections
            .update(cx, |sidebar, cx| sidebar.open_when_listed(connection, cx));
    }

    fn open_page(&mut self, page: Page, (window, cx): (&mut Window, &mut Context<Self>)) {
        let purpose = Purpose::Page(page);
        let open = self.tabs.iter().position(|tab| tab.purpose == purpose);
        match open {
            Some(position) => self.tabs.activate(position),
            None => {
                let view = open_page(page, &self.services, (window, cx));
                let tab = OpenTab::showing(view, (TabId::generate(), purpose), (window, cx));
                self.tabs.open(tab);
            }
        }
        self.show_active_tab(window, cx);
    }

    /// Never runs what it opens.
    pub(super) fn open_found(
        &mut self,
        found: &OpenFound,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        match (&found.target, found.open_as) {
            (Target::Object(connection, object), OpenAs::Console) => {
                let console = SavedTab {
                    connection: Some(*connection),
                    database: self.database_of((*connection, object), cx),
                    ..SavedTab::new(TabKind::Console)
                };
                self.open_tab(&console, (window, cx));
            }
            (Target::Connection(connection), OpenAs::Console) => {
                self.open_text((*connection, ""), (window, cx));
            }
            (Target::Object(connection, object), OpenAs::Structure) => {
                self.open_structure((*connection, object), (window, cx));
            }
            (Target::Object(connection, object), OpenAs::Usual)
                if object.kind == ObjectKind::Function =>
            {
                self.open_structure((*connection, object), (window, cx));
            }
            (Target::Object(connection, object), OpenAs::Usual) => {
                self.open_object((*connection, object), (window, cx));
            }
            (Target::Connection(_), OpenAs::Structure) => {}
            (Target::Connection(connection), OpenAs::Usual) => {
                self.go_to_connections(window, cx);
                self.connections
                    .update(cx, |sidebar, cx| sidebar.open_when_listed(*connection, cx));
            }
            (Target::Tab(tab), _) => {
                let position = self.tabs.iter().position(|open| open.id == *tab);
                if let Some(position) = position {
                    self.tabs.activate(position);
                    self.show_active_tab(window, cx);
                }
            }
            (Target::SavedQuery(query), _) => self.open_saved_query(*query, (window, cx)),
            (Target::Run(run), _) => self.open_run(*run, (window, cx)),
        }
    }

    /// Where a run has to start to find it, on engines where it can choose.
    fn database_of(
        &self,
        (connection, object): (ConnectionId, &ObjectRef),
        cx: &App,
    ) -> Option<String> {
        let known = self.services.known.read(cx).find(connection)?;
        match known.engine.descriptor().databases {
            DatabaseChoice::OnePerConnection => None,
            DatabaseChoice::OnePerRun { .. } => object.path.first().cloned(),
        }
    }

    /// Shows a table or collection in the sidebar. The view of its rows (#20) opens a tab here
    /// instead.
    fn open_object(
        &mut self,
        (connection, object): (ConnectionId, &ObjectRef),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.go_to_connections(window, cx);
        self.connections.update(cx, |sidebar, cx| {
            sidebar.show_object((connection, &object.path), cx);
        });
    }

    fn open_structure(
        &mut self,
        (connection, object): (ConnectionId, &ObjectRef),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let purpose = Purpose::Structure(connection, object.clone());
        let open = self.tabs.iter().position(|tab| tab.purpose == purpose);
        if let Some(position) = open {
            self.tabs.activate(position);
            return self.show_active_tab(window, cx);
        }
        let Some(known) = self.services.known.read(cx).find(connection).cloned() else {
            return;
        };
        let services = self.services.clone();
        let asked = (&known, object.clone());
        let structure = cx.new(|cx| Structure::new(asked, services, (window, cx)));
        let changes = vec![
            // Its title and the panel beside it are drawn here.
            cx.observe(&structure, |_, _, cx| cx.notify()),
            cx.subscribe_in(&structure, window, |shell, _, found, window, cx| {
                shell.open_found(found, (window, cx));
            }),
        ];
        let view = OpenView {
            view: Box::new(structure),
            changes,
        };
        let tab = OpenTab::showing(view, (TabId::generate(), purpose), (window, cx));
        self.tabs.open(tab);
        if structure::has_details(object.kind) && !self.details.is_shown() {
            self.toggle_details(window, cx);
        }
        self.show_active_tab(window, cx);
    }

    fn open_saved_query(
        &mut self,
        id: SavedQueryId,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let open = self
            .tabs
            .iter()
            .position(|tab| tab.view.content(cx).saved_query == Some(id));
        if let Some(position) = open {
            self.tabs.activate(position);
            return self.show_active_tab(window, cx);
        }
        let Some(query) = self.services.queries.read(cx).find(id) else {
            return;
        };
        let known = self.services.known.read(cx);
        let has_choice = known.all().len() > 1;
        match query.connection.or_else(|| only_connection(known)) {
            None if has_choice => self.search(LookFor::ConnectionFor(id), (window, cx)),
            connection => self.open_query_on((id, connection), (window, cx)),
        }
    }

    fn open_query_on(
        &mut self,
        (id, connection): (SavedQueryId, Option<ConnectionId>),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let Some(query) = self.services.queries.read(cx).find(id) else {
            return;
        };
        let console = SavedTab {
            connection,
            text: query.source.as_str().into(),
            saved_query: Some(id),
            ..SavedTab::new(TabKind::Console)
        };
        self.open_tab(&console, (window, cx));
    }

    fn open_run(&self, id: HistoryId, (window, cx): (&mut Window, &mut Context<Self>)) {
        let history = History::new(self.services.store.clone());
        let loading = self
            .services
            .bridge
            .run(async move { history.find(id).await });
        cx.spawn_in(window, async move |shell, cx| {
            let loaded = loading.await.map_err(AppError::BackgroundWork);
            // The window may be closed by now.
            match loaded.and_then(|it| it.map_err(AppError::HistoryNotRead)) {
                Ok(run) => shell
                    .update_in(cx, |shell, window, cx| {
                        shell.open_text((run.connection, &run.source), (window, cx));
                    })
                    .unwrap_or(()),
                Err(error) => cx
                    .update(|_, cx| alert::show(error, Afterwards::KeepRunning, cx))
                    .unwrap_or(()),
            }
        })
        .detach();
    }

    pub(super) fn open_text(
        &mut self,
        (connection, text): (ConnectionId, &str),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let console = SavedTab {
            connection: Some(connection),
            text: text.into(),
            ..SavedTab::new(TabKind::Console)
        };
        self.open_tab(&console, (window, cx));
    }

    fn search_or_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.leave_palette(window, cx);
        }
        let in_front = self.tabs.active_position();
        let others = self.tabs.iter().enumerate();
        let tabs = others
            .filter(|(position, _)| *position != in_front)
            .map(|(_, tab)| {
                let label = Label {
                    icon: tab.view.logo(cx),
                    name: tab.view.title(cx),
                    detail: Detail::words("open tab"),
                };
                let connection = tab.view.content(cx).connection;
                Item::new((Target::Tab(tab.id), Kind::Tab), label, connection)
            })
            .collect();
        let active = self.tabs.active();
        let current = active.and_then(|tab| tab.view.content(cx).connection);
        self.search(LookFor::Everything { tabs, current }, (window, cx));
    }

    fn search(&mut self, look_for: LookFor, (window, cx): (&mut Window, &mut Context<Self>)) {
        let came_from = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let services = self.services.clone();
        let palette = cx.new(|cx| Palette::new((look_for, &came_from), services, (window, cx)));
        self.palette = Some(OpenPalette {
            _events: cx.subscribe_in(&palette, window, |shell, _, event, window, cx| {
                shell.follow_palette(event, (window, cx));
            }),
            palette,
            came_from,
        });
        cx.notify();
    }

    fn follow_palette(
        &mut self,
        event: &PaletteEvent,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.leave_palette(window, cx);
        match event {
            PaletteEvent::Leave => {}
            PaletteEvent::Open(found) => self.open_found(found, (window, cx)),
            PaletteEvent::OpenOn(query, connection) => {
                self.open_query_on((*query, Some(*connection)), (window, cx));
            }
            PaletteEvent::Run(command) => {
                window.dispatch_action(command.action.boxed_clone(), cx);
            }
        }
    }

    /// Gives the keyboard back, unless something else already took it.
    fn leave_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenPalette {
            palette, came_from, ..
        }) = self.palette.take()
        else {
            return;
        };
        if palette.focus_handle(cx).is_focused(window) {
            came_from.focus(window, cx);
        }
        cx.notify();
    }
}
