//! Folders, connections, and what is in the connections that are open.

mod changes;
mod drag;
mod keys;
mod landing;
mod link;
mod menu;
mod navigation;
mod objects;
mod rename;
mod row_view;
mod rows;
mod saved_connections;
#[cfg(test)]
pub mod tests;
mod view;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use datawicket_core::connection::{ConnectionId, FolderId};
use datawicket_store::Item;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window,
};

pub use self::{
    keys::shortcuts,
    saved_connections::{
        EditedConnection, LAST, NewConnection, SavedConnections, has_same_destination,
    },
};
use self::{
    landing::Zone,
    link::{Link, Listing, SignIn, Status, list, person},
    objects::Contents,
    rename::Renaming,
    rows::{Fold, FolderRow, Note, Row, RowKey},
};
use crate::{
    connection_form::Subject,
    console::{SHOWN_AFTER, sentence},
    saved_tree::SavedTree,
    services::Services,
};

pub struct Sidebar {
    services: Services,
    /// Rows act on what the shell handles, whatever has the keyboard now.
    shell: FocusHandle,
    list: FocusHandle,
    scroll: UniformListScrollHandle,
    collapsed: BTreeSet<FolderId>,
    links: BTreeMap<ConnectionId, Link>,
    filter: String,
    rows: Vec<Row>,
    selected: Option<RowKey>,
    renaming: Option<Renaming>,
    /// Renamed as soon as it is in the list.
    just_made: Option<Item>,
    /// Opened as soon as it is in the list.
    just_saved: Option<ConnectionId>,
    /// How often a row's menu was asked for.
    menus: usize,
    /// Where what is being dragged would go.
    drop_at: Option<(Item, Zone)>,
    _known: Subscription,
}

pub enum SidebarEvent {
    OpenForm(Subject),
    /// Other folders are collapsed now.
    Folded,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(
        (services, shell, collapsed): (Services, FocusHandle, BTreeSet<FolderId>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let known = cx.observe_in(&services.known, window, |sidebar, _, window, cx| {
            sidebar.follow_known(cx);
            sidebar.open_just_saved(cx);
            sidebar.rename_just_made(window, cx);
        });
        let mut sidebar = Self {
            services,
            shell,
            list: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            collapsed,
            links: BTreeMap::new(),
            filter: String::new(),
            rows: Vec::new(),
            selected: None,
            renaming: None,
            just_made: None,
            just_saved: None,
            menus: 0,
            drop_at: None,
            _known: known,
        };
        sidebar.follow_known(cx);
        sidebar
    }

    pub fn collapsed(&self) -> &BTreeSet<FolderId> {
        &self.collapsed
    }

    /// The folder of the selected row, for something new.
    pub fn folder_for_new(&self, cx: &App) -> Option<FolderId> {
        match self.selected_item()? {
            Item::Folder(id) => Some(id),
            Item::Connection(id) => self.saved(cx).connection(id)?.saved.folder,
        }
    }

    /// Opens a connection and lists what is in it.
    pub fn open(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let connections = self.services.connections.clone();
        let Some(link) = self.links.get_mut(&id) else {
            return;
        };
        if !matches!(link.contents, Some(Contents::Listed(_))) {
            link.contents = Some(Contents::Loading);
        }
        link.sign_in = SignIn::NotAsked;
        link.asked = Some(Instant::now());
        let listing = self.services.bridge.run(list(connections, id));
        link.work = Some(cx.spawn(async move |sidebar, cx| {
            let listing = listing.await.unwrap_or_else(|panic| {
                Listing::Finished(Contents::Failed(sentence(&panic.to_string()).into()))
            });
            sidebar
                .update(cx, |sidebar, cx| sidebar.finish_opening((id, listing), cx))
                .unwrap_or(());
        }));
        cx.spawn(async move |sidebar, cx| {
            cx.background_executor().timer(SHOWN_AFTER).await;
            sidebar.update(cx, Self::state_changed).unwrap_or(());
        })
        .detach();
        self.state_changed(cx);
    }

    /// Its folder is unfolded too.
    pub fn open_when_listed(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        self.filter.clear();
        self.just_saved = Some(id);
        self.open_just_saved(cx);
    }

    fn open_just_saved(&mut self, cx: &mut Context<Self>) {
        let links = &self.links;
        let Some(id) = self.just_saved.take_if(|id| links.contains_key(id)) else {
            return;
        };
        let saved = self.saved(cx);
        let mut folder = saved.folder_of(Item::Connection(id)).flatten();
        let mut above = vec![];
        while let Some(id) = folder {
            above.push(id);
            folder = saved.folder_of(Item::Folder(id)).flatten();
        }
        self.collapsed.retain(|id| !above.contains(id));
        cx.emit(SidebarEvent::Folded);
        self.open(id, cx);
        self.select(RowKey::Item(Item::Connection(id)), cx);
    }

    fn finish_opening(&mut self, (id, listing): (ConnectionId, Listing), cx: &mut Context<Self>) {
        if let Some(link) = self.links.get_mut(&id) {
            link.contents = match listing {
                Listing::Finished(contents) => Some(contents),
                Listing::NotOpened => None,
            };
            link.work = None;
        }
        self.state_changed(cx);
    }

    /// In the browser. Opens the connection afterwards.
    fn sign_in_to_aws(&mut self, (id, profile): (ConnectionId, String), cx: &mut Context<Self>) {
        let Some(link) = self.links.get_mut(&id) else {
            return;
        };
        link.sign_in = SignIn::Waiting;
        let signing_in = self
            .services
            .bridge
            .run((self.services.sign_in_to_aws)(profile));
        link.work = Some(cx.spawn(async move |sidebar, cx| {
            let reason = match signing_in.await {
                Ok(Ok(())) => {
                    return sidebar
                        .update(cx, |sidebar, cx| sidebar.open(id, cx))
                        .unwrap_or(());
                }
                Ok(Err(error)) => error.to_string(),
                Err(panic) => panic.to_string(),
            };
            sidebar
                .update(cx, |sidebar, cx| sidebar.sign_in_failed((id, &reason), cx))
                .unwrap_or(());
        }));
        self.state_changed(cx);
    }

    fn sign_in_failed(&mut self, (id, reason): (ConnectionId, &str), cx: &mut Context<Self>) {
        if let Some(link) = self.links.get_mut(&id) {
            link.sign_in = SignIn::Failed(sentence(reason).into());
        }
        self.state_changed(cx);
    }

    fn saved<'a>(&self, cx: &'a App) -> &'a SavedTree {
        &self.services.known.read(cx).tree
    }

    fn follow_known(&mut self, cx: &mut Context<Self>) {
        let known: BTreeSet<_> = self.saved(cx).connections.iter().map(|it| it.id).collect();
        self.links.retain(|id, _| known.contains(id));
        for id in known {
            let connections = &self.services.connections;
            self.links
                .entry(id)
                .or_insert_with(|| Link::new(connections.state(person(id)), cx));
        }
        self.state_changed(cx);
    }

    /// Lists again after anything the rows depend on has changed.
    fn state_changed(&mut self, cx: &mut Context<Self>) {
        let before = self.position();
        let filter = self.filter.to_lowercase();
        self.rows = rows::Listing {
            saved: self.saved(cx),
            collapsed: &self.collapsed,
            contents: |id| self.links.get(&id)?.contents_to_show(),
            filter: &filter,
        }
        .rows();
        // The row that took the place of one that is gone.
        if let (Some(before), None) = (before, self.position()) {
            self.selected = self
                .rows
                .get(before.min(self.rows.len().saturating_sub(1)))
                .map(Row::key);
        }
        cx.notify();
    }

    fn position(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.key() == *selected)
    }

    fn selected_item(&self) -> Option<Item> {
        match self.selected.as_ref()? {
            RowKey::Item(item) => Some(*item),
            RowKey::Object(id, _) | RowKey::Note(id) => Some(Item::Connection(*id)),
            RowKey::ChangedOutside(_) => None,
        }
    }

    fn select(&mut self, key: RowKey, cx: &mut Context<Self>) {
        self.selected = Some(key);
        if let Some(position) = self.position() {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn select_at(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(position) {
            self.select(row.key(), cx);
        }
    }

    fn select_above(&mut self, cx: &mut Context<Self>) {
        let position = self.position().map_or(0, |it| it.saturating_sub(1));
        self.select_at(position, cx);
    }

    fn select_below(&mut self, cx: &mut Context<Self>) {
        let position = self.position().map_or(0, |it| it + 1);
        self.select_at(position, cx);
    }

    fn row(&self) -> Option<&Row> {
        self.rows.get(self.position()?)
    }

    /// What a click or Return does.
    fn activate(&mut self, cx: &mut Context<Self>) {
        match self.row() {
            Some(Row::Folder(FolderRow { id, fold, .. })) => self.fold((*id, opposite(*fold)), cx),
            Some(Row::Connection { id, .. }) => self.activate_connection(*id, cx),
            Some(Row::Note {
                connection, note, ..
            }) => {
                let connection = *connection;
                match note {
                    Note::Loading | Note::Empty => return,
                    Note::NeedsAwsSignIn => self.activate_connection(connection, cx),
                    Note::Failed(_) => self.open(connection, cx),
                }
                // The note is gone.
                self.select(RowKey::Item(Item::Connection(connection)), cx);
            }
            Some(Row::Object { .. } | Row::ChangedOutside(_)) | None => {}
        }
    }

    fn activate_connection(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let Some(link) = self.links.get(&id) else {
            return;
        };
        match (link.status(), &link.contents) {
            (Status::NeedsAwsSignIn { profile }, _) => self.sign_in_to_aws((id, profile), cx),
            (Status::Failed(_), _) | (Status::Closed | Status::Open, None) => self.open(id, cx),
            (Status::Closed | Status::Open | Status::Opening(_), Some(_)) => self.close_up(id, cx),
            (Status::Opening(_), None) | (Status::WaitingForBrowser, _) => {}
        }
    }

    /// Hides what is in a connection. Its session stays open.
    fn close_up(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        if let Some(link) = self.links.get_mut(&id) {
            link.contents = None;
            link.work = None;
        }
        self.state_changed(cx);
    }

    fn fold(&mut self, (id, fold): (FolderId, Fold), cx: &mut Context<Self>) {
        match fold {
            Fold::Collapsed => self.collapsed.insert(id),
            Fold::Open => self.collapsed.remove(&id),
        };
        cx.emit(SidebarEvent::Folded);
        self.state_changed(cx);
    }

    fn unfold(&mut self, cx: &mut Context<Self>) {
        match self.row() {
            Some(Row::Folder(FolderRow {
                id,
                fold: Fold::Collapsed,
                ..
            })) => self.fold((*id, Fold::Open), cx),
            Some(Row::Connection { id, .. })
                if self
                    .links
                    .get(id)
                    .is_some_and(|link| link.contents.is_none()) =>
            {
                self.activate_connection(*id, cx);
            }
            Some(
                Row::Folder(_)
                | Row::Connection { .. }
                | Row::Object { .. }
                | Row::Note { .. }
                | Row::ChangedOutside(_),
            )
            | None => self.select_below(cx),
        }
    }

    fn fold_up(&mut self, cx: &mut Context<Self>) {
        match self.row() {
            Some(Row::Folder(FolderRow {
                id,
                fold: Fold::Open,
                ..
            })) if self.filter.is_empty() => self.fold((*id, Fold::Collapsed), cx),
            Some(Row::Object { connection, .. } | Row::Note { connection, .. }) => {
                self.select(RowKey::Item(Item::Connection(*connection)), cx);
            }
            Some(Row::Connection { id, .. })
                if self
                    .links
                    .get(id)
                    .is_some_and(|link| link.contents.is_some()) =>
            {
                self.close_up(*id, cx);
            }
            Some(Row::Folder(_) | Row::Connection { .. }) => {
                let above = self
                    .selected_item()
                    .and_then(|item| self.saved(cx).folder_of(item)?);
                if let Some(folder) = above {
                    self.select(RowKey::Item(Item::Folder(folder)), cx);
                }
            }
            Some(Row::ChangedOutside(_)) | None => {}
        }
    }

    fn edit(&self, cx: &mut Context<Self>) {
        if let Some(Item::Connection(id)) = self.selected_item() {
            cx.emit(SidebarEvent::OpenForm(Subject::Saved(id)));
        }
    }

    fn type_into_filter(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let typed = keystroke.key_char.as_ref().filter(|typed| {
            !(modifiers.platform || modifiers.control || modifiers.function)
                && !typed.chars().any(char::is_control)
        });
        if let Some(typed) = typed
            && self.renaming.is_none()
        {
            let filter = format!("{}{typed}", self.filter);
            self.filter_by(filter.trim_start().to_owned(), cx);
            cx.stop_propagation();
        }
    }

    /// Selects the first row with a name that matches, so that Return opens it.
    fn filter_by(&mut self, filter: String, cx: &mut Context<Self>) {
        self.filter = filter;
        self.state_changed(cx);
        let wanted = self.filter.to_lowercase();
        let found = self
            .rows
            .iter()
            .find(|row| self.name_of(row, cx).to_lowercase().contains(&wanted));
        if let Some(found) = found.filter(|_| !self.filter.is_empty()) {
            self.select(found.key(), cx);
        }
    }

    fn name_of(&self, row: &Row, cx: &App) -> String {
        match row {
            Row::Folder(FolderRow { name, .. }) => name.to_string(),
            Row::Connection { id, .. } => self
                .saved(cx)
                .connection(*id)
                .map(|it| it.saved.name.clone())
                .unwrap_or_default(),
            Row::Object { object, .. } => object.name.to_string(),
            Row::Note { .. } | Row::ChangedOutside(_) => String::new(),
        }
    }

    fn shorten_filter(&mut self, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.pop();
        self.filter_by(filter, cx);
    }
}

fn opposite(fold: Fold) -> Fold {
    match fold {
        Fold::Open => Fold::Collapsed,
        Fold::Collapsed => Fold::Open,
    }
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.list.clone()
    }
}
