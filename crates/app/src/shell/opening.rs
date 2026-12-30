//! Everything that opens a tab, and the search it can come from.

use datawicket_core::{
    browse::Condition,
    catalog::ObjectRef,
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
        NewQuery, SearchOrJump, ShowAgents, ShowApprovals, ShowDetails, ShowHistory,
        ShowSavedQueries, ShowSettings, ToggleDetails, ToggleSidebar, Zoom,
    },
    alert::{self, Afterwards},
    connection_form::{ConnectionForm, Subject},
    console::only_connection,
    data::{ObjectTab, TabEvent},
    error::AppError,
    palette::{
        Detail, Item, Kind, Label, LookFor, OpenAs, OpenFound, Palette, PaletteEvent, Target,
    },
    services::KnownConnection,
    sidebar::{MissingPassword, SidebarEvent, holds_rows},
    structure::has_details,
};

/// What to show of a table or collection.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    /// Those that meet all of these.
    Rows(Vec<Condition>),
    Structure,
}

/// The search over everything, above the tabs.
pub struct OpenPalette {
    pub palette: Entity<Palette>,
    /// What had the keyboard before.
    came_from: FocusHandle,
    _events: Subscription,
}

impl Shell {
    pub(super) fn with_actions(element: Div, cx: &mut Context<Self>) -> Div {
        let element = Self::with_window_actions(element, cx);
        Self::with_pages(element, cx)
            .on_action(cx.listener(|shell, _: &NewQuery, window, cx| shell.open_query(window, cx)))
            .on_action(cx.listener(|shell, _: &SearchOrJump, window, cx| {
                shell.search_or_leave(window, cx);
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
    }

    fn with_window_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|shell, _: &ToggleSidebar, window, cx| {
                shell.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleDetails, window, cx| {
                shell.toggle_details(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ShowDetails, window, cx| {
                shell.show_details(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &CloseWindow, window, cx| {
                shell.close_window(window, cx);
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
    }

    fn with_pages(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|shell, _: &ShowAgents, window, cx| {
                shell.open_page(Page::Agents, (window, cx));
                shell.show_details(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ShowApprovals, window, cx| {
                shell.open_page(Page::Approvals, (window, cx));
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
            SidebarEvent::OpenForm(subject) => {
                self.open_form(*subject, (window, cx));
            }
            SidebarEvent::AskPassword(missing) => self.ask_password(*missing, (window, cx)),
            SidebarEvent::OpenObject(connection, object, open_as) => {
                let found = OpenFound {
                    target: Target::Object(*connection, object.clone()),
                    open_as: *open_as,
                };
                self.open_found(&found, (window, cx));
            }
            SidebarEvent::NewQuery(id) => {
                let tab = SavedTab {
                    connection: Some(*id),
                    ..SavedTab::new(TabKind::Console)
                };
                self.open_tab(&tab, (window, cx));
            }
            SidebarEvent::Folded => self.save(window, cx),
        }
    }

    fn open_form(&mut self, subject: Subject, (window, cx): (&mut Window, &mut Context<Self>)) {
        if self.bring_form(subject, (window, cx)).is_some() {
            self.show_active_tab(window, cx);
        }
    }

    /// The tab in front has the form now. `None` when the connection is gone.
    fn bring_form(
        &mut self,
        subject: Subject,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Option<Entity<ConnectionForm>> {
        let open = self.tabs.iter().enumerate().find_map(|(position, tab)| {
            let Purpose::Form(form) = &tab.purpose else {
                return None;
            };
            (form.read(cx).subject() == subject).then(|| (position, form.clone()))
        });
        Some(match (subject, open) {
            (Subject::Saved(_), Some((position, form))) => {
                self.tabs.activate(position);
                form
            }
            (Subject::New(_), _) | (Subject::Saved(_), None) => {
                let id = TabId::generate();
                let (form, view) = open_form((subject, id), &self.services, (window, cx))?;
                let tab = OpenTab::showing(view, (id, Purpose::Form(form.clone())), (window, cx));
                self.tabs.open(tab);
                form
            }
        })
    }

    fn ask_password(
        &mut self,
        missing: MissingPassword,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let sidebar = self.connections.read(cx);
        if !sidebar.is_waited_for(missing.opened, window) {
            return;
        }
        let Some(form) = self.bring_form(Subject::Saved(missing.lacking), (window, cx)) else {
            return;
        };
        form.update(cx, |form, cx| {
            form.ask_password(missing.opened, (window, cx))
        });
        self.show_active_tab(window, cx);
    }

    /// Closes the form and lists what is in its connection.
    pub(super) fn finish_form(
        &mut self,
        (tab, connection): (TabId, ConnectionId),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let open = self.tabs.iter().enumerate();
        let Some((position, open)) = open.into_iter().find(|(_, open)| open.id == tab) else {
            return;
        };
        let has_keyboard = matches!(
            &open.purpose,
            Purpose::Form(form) if form.read(cx).has_keyboard((window, cx))
        );
        let elsewhere = window.focused(cx).filter(|_| !has_keyboard);
        self.tabs.close(position);
        self.show_active_tab(window, cx);
        // Saving takes a while. Who went on meanwhile keeps typing where they are.
        if let Some(elsewhere) = elsewhere {
            elsewhere.focus(window, cx);
            return self
                .connections
                .update(cx, |sidebar, cx| sidebar.open_behind(connection, cx));
        }
        self.go_to_connections(window, cx);
        self.connections
            .update(cx, |sidebar, cx| sidebar.open_when_listed(connection, cx));
    }

    pub fn open_page(&mut self, page: Page, (window, cx): (&mut Window, &mut Context<Self>)) {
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
                self.open_object((*connection, object, Part::Structure), (window, cx));
            }
            (Target::Object(connection, object), OpenAs::Usual) => {
                let part = match holds_rows(object.kind) {
                    true => Part::Rows(Vec::new()),
                    false => Part::Structure,
                };
                self.open_object((*connection, object, part), (window, cx));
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

    /// In the tab it has already, if there is one.
    fn open_object(
        &mut self,
        (connection, object, part): (ConnectionId, &ObjectRef, Part),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let open = self.tabs.iter().enumerate().find_map(|(position, tab)| {
            let Purpose::Object(tab) = &tab.purpose else {
                return None;
            };
            (tab.read(cx).is_about((connection, object))).then(|| (position, tab.clone()))
        });
        let tab = match open {
            Some((position, tab)) => {
                self.tabs.activate(position);
                tab
            }
            None => {
                let Some(known) = self.services.known.read(cx).find(connection).cloned() else {
                    return;
                };
                self.new_object_tab((&known, object), (window, cx))
            }
        };
        let shows_structure = part == Part::Structure;
        tab.update(cx, |tab, cx| match part {
            Part::Rows(conditions) => tab.show_rows(conditions, (window, cx)),
            Part::Structure => tab.show_structure(None, (window, cx)),
        });
        if shows_structure && has_details(object.kind) && !self.details.is_shown() {
            self.toggle_details(window, cx);
        }
        self.show_active_tab(window, cx);
    }

    fn new_object_tab(
        &mut self,
        (known, object): (&KnownConnection, &ObjectRef),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Entity<ObjectTab> {
        let tab = cx.new(|_| ObjectTab::new((known, object.clone()), self.services.clone()));
        let changes = vec![
            // Its title, the strip below it and the panel beside it are drawn here.
            cx.observe(&tab, |_, _, cx| cx.notify()),
            cx.subscribe_in(&tab, window, |shell, _, event, window, cx| {
                shell.follow_object_tab(event, (window, cx));
            }),
        ];
        let view = OpenView {
            view: Box::new(tab.clone()),
            changes,
        };
        let purpose = Purpose::Object(tab.clone());
        let open = OpenTab::showing(view, (TabId::generate(), purpose), (window, cx));
        self.tabs.open(open);
        tab
    }

    fn follow_object_tab(
        &mut self,
        event: &TabEvent,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        match event {
            TabEvent::Open(found) => self.open_found(found, (window, cx)),
            TabEvent::OpenRows(connection, object, conditions) => {
                let part = Part::Rows(conditions.clone());
                self.open_object((*connection, object, part), (window, cx));
            }
            TabEvent::OpenQuery(connection, text) => {
                self.open_text((*connection, text), (window, cx));
            }
        }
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
        let is_its_own = query.connection == connection;
        let console = SavedTab {
            connection,
            database: query.database.clone().filter(|_| is_its_own),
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
                        let console = SavedTab {
                            connection: Some(run.connection),
                            database: run.database,
                            text: run.source.as_str().into(),
                            ..SavedTab::new(TabKind::Console)
                        };
                        shell.open_tab(&console, (window, cx));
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
