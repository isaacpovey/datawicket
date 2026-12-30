//! Folders, connections, and what is in the connections that are open.

mod aws;
mod changes;
mod drag;
mod filter;
mod keys;
mod landing;
mod link;
mod listing;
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
    mem,
    time::Instant,
};

use datawicket_core::{
    catalog::ObjectRef,
    connection::{ConnectionId, FolderId},
};
use datawicket_store::Item;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollStrategy,
    Subscription, UniformListScrollHandle, Window,
};

pub use self::{
    keys::{Delete, Duplicate, EditConnection, MoveOnePlace, Rename, shortcuts},
    landing::Direction,
    link::person,
    objects::holds_rows,
    rows::{Fold, FolderRow},
    saved_connections::{
        EditedConnection, LAST, NewConnection, SavedConnections, has_same_destination,
    },
};
use self::{
    landing::Zone,
    link::{Link, SignIn, Status, Work},
    listing::{follow_listing, list},
    objects::Contents,
    rename::Renaming,
    rows::{Note, Row, RowKey},
};
use crate::{
    connection_form::Subject,
    console::SHOWN_AFTER,
    palette::{OpenAs, SchemaChanged},
    saved_tree::SavedTree,
    services::Services,
    shell::Page,
    updates::UpdateLine,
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
    /// The same, while the person is busy elsewhere.
    saved_behind: BTreeSet<ConnectionId>,
    /// What the person opened last, until they type something else here.
    waits_for: Option<ConnectionId>,
    /// What the tab in front shows, whose row stands out.
    in_front: Option<InFront>,
    /// How often a row's menu was asked for.
    menus: usize,
    /// Where what is being dragged would go.
    drop_at: Option<(Item, Zone)>,
    update: Entity<UpdateLine>,
    _changes: [Subscription; 5],
}

/// What the tab in front shows, when the sidebar has a row for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InFront {
    Page(Page),
    Object(ConnectionId, ObjectRef),
}

pub enum SidebarEvent {
    NewQuery(ConnectionId),
    OpenForm(Subject),
    AskPassword(MissingPassword),
    OpenObject(ConnectionId, ObjectRef, OpenAs),
    /// Other folders are collapsed now.
    Folded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingPassword {
    pub opened: ConnectionId,
    /// Has none saved. Of a pair, this can be the reader.
    pub lacking: ConnectionId,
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
            sidebar.open_saved_behind(cx);
            sidebar.rename_just_made(window, cx);
        });
        let changes = [
            known,
            cx.observe(&services.agents, |_, _, cx| cx.notify()),
            cx.observe(&services.asking, |_, _, cx| cx.notify()),
            cx.observe(&services.waiting, |_, _, cx| cx.notify()),
            cx.subscribe(&services.names, |sidebar, _, SchemaChanged(id), cx| {
                sidebar.list_again(*id, cx);
            }),
        ];
        let mut sidebar = Self {
            update: cx.new(|cx| UpdateLine::new(&services, window, cx)),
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
            saved_behind: BTreeSet::new(),
            waits_for: None,
            in_front: None,
            menus: 0,
            drop_at: None,
            _changes: changes,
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
        if !matches!(
            link.contents,
            Some(Contents::Listed(_) | Contents::Outdated(..))
        ) {
            link.contents = Some(Contents::Loading);
        }
        link.sign_in = SignIn::NotAsked;
        link.asked = Some(Instant::now());
        let listing = self.services.bridge.run(list(connections, id));
        link.work = Some(Work::new(follow_listing((id, listing), cx)));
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

    /// Leaves the filter, the folders and the selected row as they are.
    pub fn open_behind(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        self.saved_behind.insert(id);
        self.open_saved_behind(cx);
    }

    fn open_saved_behind(&mut self, cx: &mut Context<Self>) {
        let (listed, unlisted): (BTreeSet<_>, _) = mem::take(&mut self.saved_behind)
            .into_iter()
            .partition(|id| self.links.contains_key(id));
        self.saved_behind = unlisted;
        for id in listed {
            self.open(id, cx);
        }
    }

    pub fn mark(&mut self, in_front: Option<InFront>, cx: &mut Context<Self>) {
        self.in_front = in_front;
        cx.notify();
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
        self.waits_for = Some(id);
        self.open(id, cx);
        self.select(RowKey::Item(Item::Connection(id)), cx);
    }

    fn saved<'a>(&self, cx: &'a App) -> &'a SavedTree {
        &self.services.known.read(cx).tree
    }

    fn follow_known(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved(cx);
        let known: BTreeMap<_, _> = saved
            .connections
            .iter()
            .map(|it| (it.id, saved.settings(&it.saved)))
            .collect();
        self.links.retain(|id, _| known.contains_key(id));
        let mut to_list = vec![];
        for (id, connection) in known {
            let before = self.links.get(&id);
            if before.is_some_and(|link| link.connection.has_same_catalog(&connection)) {
                continue;
            }
            // What was listed is in another database.
            if before.is_some_and(|link| link.contents.is_some()) {
                to_list.push(id);
            }
            let state = self.services.connections.state(person(id));
            self.links.insert(id, Link::new((connection, state), cx));
        }
        for id in to_list {
            self.open(id, cx);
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

    fn page(&self) -> Option<Page> {
        match self.in_front {
            Some(InFront::Page(page)) => Some(page),
            Some(InFront::Object(..)) | None => None,
        }
    }

    fn is_in_front(&self, key: &RowKey) -> bool {
        match (&self.in_front, key) {
            (Some(InFront::Object(connection, object)), RowKey::Object(on, path)) => {
                connection == on && object.path[..] == path[..]
            }
            _ => false,
        }
    }

    /// Whether the object of the tab in front is what matters, not the row that was last chosen here.
    fn is_left(&self, (window, cx): (&Window, &App)) -> bool {
        matches!(self.in_front, Some(InFront::Object(..)))
            && !self.list.contains_focused(window, cx)
    }

    /// Opening takes a while. Who went on to something else meanwhile must not find the keyboard in
    /// the password field of this connection.
    pub fn is_waited_for(&self, id: ConnectionId, window: &Window) -> bool {
        // Not when the keyboard is in the name that a row is given.
        self.list.is_focused(window)
            && self.waits_for == Some(id)
            && self.selected_item() == Some(Item::Connection(id))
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
                    Note::WaitingForBrowser => self.close_up(connection, cx),
                    Note::NeedsPassword | Note::Failed(_) => {
                        self.waits_for = Some(connection);
                        self.open(connection, cx);
                    }
                }
                // The note is gone.
                self.select(RowKey::Item(Item::Connection(connection)), cx);
            }
            Some(Row::Object { .. }) => self.open_object(OpenAs::Usual, cx),
            Some(Row::ChangedOutside(_)) | None => {}
        }
    }

    fn open_object(&self, open_as: OpenAs, cx: &mut Context<Self>) {
        let Some(Row::Object {
            connection, object, ..
        }) = self.row()
        else {
            return;
        };
        let object = ObjectRef {
            kind: object.kind,
            path: object.path.to_vec(),
        };
        cx.emit(SidebarEvent::OpenObject(*connection, object, open_as));
    }

    fn activate_connection(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        self.waits_for = Some(id);
        let Some(link) = self.links.get(&id) else {
            return;
        };
        match (link.status(), &link.contents) {
            (Status::NeedsAwsSignIn { profile }, _) => self.sign_in_to_aws((id, profile), cx),
            // One can be saved since then. When there is still none, it asks.
            (Status::NeedsPassword(_) | Status::Failed(_), _)
            | (Status::Closed | Status::Open, None) => self.open(id, cx),
            (Status::Closed | Status::Open | Status::Opening(_), Some(_)) => self.close_up(id, cx),
            (Status::Opening(_), None) | (Status::WaitingForBrowser, _) => {}
        }
    }

    /// Hides what is in a connection, and gives up what it waits for. Its session stays open.
    fn close_up(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        if let Some(link) = self.links.get_mut(&id) {
            link.contents = None;
            link.sign_in = SignIn::NotAsked;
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
