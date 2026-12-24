use std::sync::Arc;

use datawicket_core::connection::{Connection, Environment, Folder, FolderId};
use datawicket_store::Item;
use datawicket_ui::{ConnectionFace, Logo};

use super::{FakeDatabase, FakeEngine, World, connection};
use crate::saved_tree::{Entry, KnownConnection, SavedTree};

/// One folder or connection a line, two spaces deeper than the folder it is in. The names of
/// folders end in `/`, and every name is used once.
pub fn tree(outline: &str) -> SavedTree {
    let mut tree = SavedTree::default();
    let mut above: Vec<FolderId> = vec![];
    for (position, line) in (0..).zip(outline.lines().filter(|line| !line.trim().is_empty())) {
        let name = line.trim_start();
        above.truncate((line.len() - name.len()) / 2);
        let parent = above.last().copied();
        match name.strip_suffix('/') {
            Some(name) => {
                let folder = Folder {
                    id: FolderId::generate(),
                    parent,
                    name: name.to_owned(),
                    position,
                };
                above.push(folder.id);
                tree.folders.push(folder);
            }
            None => tree.connections.push(known(Connection {
                name: name.to_owned(),
                folder: parent,
                position,
                ..connection(Environment::Development)
            })),
        }
    }
    tree
}

fn known(connection: Connection) -> KnownConnection {
    KnownConnection {
        id: connection.id,
        environment: connection.environment,
        face: ConnectionFace {
            logo: Logo::PostgreSql,
            name: connection.name.clone().into(),
            environment: connection.environment,
        },
        engine: Arc::new(FakeEngine::new(Arc::new(FakeDatabase::default()))),
        saved: connection,
    }
}

impl World {
    /// Before [`World::services`].
    pub fn save_tree(&self, tree: &SavedTree) {
        self.save_in(None, tree);
    }

    fn save_in(&self, folder: Option<FolderId>, tree: &SavedTree) {
        let store = self.saved().store;
        for entry in tree.inside(folder) {
            match entry {
                Entry::Folder(folder) => {
                    self.block_on(store.create_folder(folder.clone())).unwrap();
                    self.save_in(Some(folder.id), tree);
                }
                Entry::Connection(connection) => {
                    self.block_on(store.create(connection.saved.clone()))
                        .unwrap();
                }
            }
        }
    }
}

/// The other way round.
pub fn outline(tree: &SavedTree) -> String {
    lines(tree, None, "")
}

fn lines(tree: &SavedTree, folder: Option<FolderId>, indent: &str) -> String {
    tree.inside(folder)
        .into_iter()
        .map(|entry| match entry {
            Entry::Folder(folder) => {
                let below = lines(tree, Some(folder.id), &format!("{indent}  "));
                format!("{indent}{}/\n{below}", folder.name)
            }
            Entry::Connection(connection) => format!("{indent}{}\n", connection.saved.name),
        })
        .collect()
}

pub fn named(tree: &SavedTree, name: &str) -> Item {
    let folder = tree.folders.iter().find(|it| it.name == name);
    let connection = tree.connections.iter().find(|it| it.saved.name == name);
    match (folder, connection) {
        (Some(folder), _) => Item::Folder(folder.id),
        (None, Some(connection)) => Item::Connection(connection.id),
        (None, None) => panic!("nothing is called {name}"),
    }
}
