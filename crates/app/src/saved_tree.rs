use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, ConnectionId, Environment, Folder, FolderId},
    engine::Engine,
};
use datawicket_runtime::ConnectionSettings;
use datawicket_store::Item;
use datawicket_ui::ConnectionFace;

/// A saved connection that can be opened.
#[derive(Clone)]
pub struct KnownConnection {
    pub id: ConnectionId,
    pub environment: Environment,
    pub face: ConnectionFace,
    pub engine: Arc<dyn Engine>,
    pub saved: Connection,
}

/// What is saved, as the sidebar lists it.
#[derive(Clone, Default)]
pub struct SavedTree {
    pub folders: Vec<Folder>,
    pub connections: Vec<KnownConnection>,
    /// These can only be deleted. Nothing they say can be trusted, not even their folder.
    pub changed_outside: Vec<ConnectionId>,
}

#[derive(Clone, Copy)]
pub enum Entry<'a> {
    Folder(&'a Folder),
    Connection(&'a KnownConnection),
}

impl Entry<'_> {
    pub fn item(self) -> Item {
        match self {
            Self::Folder(folder) => Item::Folder(folder.id),
            Self::Connection(connection) => Item::Connection(connection.id),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Folder(folder) => &folder.name,
            Self::Connection(connection) => &connection.saved.name,
        }
    }

    fn position(self) -> i64 {
        match self {
            Self::Folder(folder) => folder.position,
            Self::Connection(connection) => connection.saved.position,
        }
    }
}

impl SavedTree {
    pub fn settings(&self, writer: &Connection) -> ConnectionSettings {
        let reader = writer
            .target
            .saved_reader()
            .and_then(|id| self.connection(id))
            .map(|known| Arc::new(known.saved.clone()));
        ConnectionSettings {
            writer: writer.clone(),
            reader,
        }
    }

    /// Keep both endpoints in the agent permissions view and in the connection editor.
    pub fn sidebar_entries(&self) -> Option<Self> {
        let readers: std::collections::BTreeSet<_> = self
            .connections
            .iter()
            .filter_map(|writer| writer.saved.target.saved_reader())
            .collect();
        if readers.is_empty() {
            return None;
        }
        let mut grouped = self.clone();
        grouped
            .connections
            .retain(|connection| !readers.contains(&connection.id));
        Some(grouped)
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.connections.is_empty() && self.changed_outside.is_empty()
    }

    pub fn connection(&self, id: ConnectionId) -> Option<&KnownConnection> {
        self.connections
            .iter()
            .find(|connection| connection.id == id)
    }

    pub fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.id == id)
    }

    /// The folder an item is in. `None` when the item is gone, `Some(None)` at the top level.
    pub fn folder_of(&self, item: Item) -> Option<Option<FolderId>> {
        match item {
            Item::Folder(id) => self.folder(id).map(|folder| folder.parent),
            Item::Connection(id) => self
                .connection(id)
                .map(|connection| connection.saved.folder),
        }
    }

    /// What is directly in a folder, or at the top level, in order.
    pub fn inside(&self, folder: Option<FolderId>) -> Vec<Entry<'_>> {
        let folders = self
            .folders
            .iter()
            .filter(|it| it.parent == folder)
            .map(Entry::Folder);
        let connections = self
            .connections
            .iter()
            .filter(|it| it.saved.folder == folder)
            .map(Entry::Connection);
        let mut entries: Vec<_> = folders.chain(connections).collect();
        entries.sort_by_key(|entry| entry.position());
        entries
    }

    /// Every connection, as the sidebar lists them.
    pub fn in_order(&self) -> Vec<&KnownConnection> {
        self.connections_below(None)
    }

    fn connections_below(&self, folder: Option<FolderId>) -> Vec<&KnownConnection> {
        let entries = self.inside(folder).into_iter();
        entries
            .flat_map(|entry| match entry {
                Entry::Folder(folder) => self.connections_below(Some(folder.id)),
                Entry::Connection(connection) => vec![connection],
            })
            .collect()
    }

    /// Every folder, each with the names of the ones around it: `Shop / Reports`.
    pub fn folder_paths(&self) -> Vec<(FolderId, String)> {
        self.paths_below(None, "")
    }

    fn paths_below(&self, parent: Option<FolderId>, above: &str) -> Vec<(FolderId, String)> {
        self.inside(parent)
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Folder(folder) => Some(folder),
                Entry::Connection(_) => None,
            })
            .flat_map(|folder| {
                let path = format!("{above}{}", folder.name);
                let below = self.paths_below(Some(folder.id), &format!("{path} / "));
                [(folder.id, path)].into_iter().chain(below)
            })
            .collect()
    }

    /// Every connection in the folder and the folders in it.
    pub fn connections_in(&self, folder: FolderId) -> usize {
        self.inside(Some(folder))
            .into_iter()
            .map(|entry| match entry {
                Entry::Folder(folder) => self.connections_in(folder.id),
                Entry::Connection(_) => 1,
            })
            .sum()
    }

    /// Whether `inner` is `outer` itself or somewhere in it.
    pub fn is_within(&self, inner: Option<FolderId>, outer: FolderId) -> bool {
        inner.is_some_and(|inner| {
            inner == outer
                || self.is_within(self.folder(inner).and_then(|folder| folder.parent), outer)
        })
    }
}
