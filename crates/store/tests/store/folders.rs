use datawicket_core::connection::{Connection, Environment, Folder, FolderId};
use datawicket_store::{
    Checked, ConnectionTree, Connections, Item, MoveItem, RenameFolder, StoreError,
};

use crate::support::{TestStore, connection, connection_id, folder, folder_id};

const LAST: i64 = i64::MAX;

/// Folder 1 holds folder 2, connection 10 and folder 3. Folder 2 holds connection 11.
/// Connection 12 is at the top level, after folder 1.
async fn sample() -> (TestStore, Connections) {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    for (number, parent) in [(1, None), (2, Some(1)), (3, Some(1))] {
        let new = Folder {
            parent: parent.map(folder_id),
            position: LAST,
            ..folder(number)
        };
        connections.create_folder(new).await.unwrap();
    }
    for (number, parent, position) in [(10, Some(1), 1), (11, Some(2), 0), (12, None, LAST)] {
        let new = Connection {
            folder: parent.map(folder_id),
            position,
            ..connection(number)
        };
        connections.create(new).await.unwrap();
    }
    (test, connections)
}

async fn names_in(connections: &Connections, parent: Option<FolderId>) -> Vec<String> {
    let ConnectionTree {
        folders,
        connections,
    } = connections.load_tree().await.unwrap();
    let folders = folders
        .into_iter()
        .filter(|folder| folder.parent == parent)
        .map(|folder| (folder.position, folder.name));
    let connections = connections
        .into_iter()
        .map(|connection| match connection {
            Checked::Trusted(connection) => connection,
            Checked::Tampered(id) => panic!("{id:?} is tampered"),
        })
        .filter(|connection| connection.folder == parent)
        .map(|connection| (connection.position, connection.name));
    let mut items: Vec<_> = folders.chain(connections).collect();
    items.sort();
    items.into_iter().map(|(_, name)| name).collect()
}

#[tokio::test]
async fn folders_nest_and_share_one_order_with_connections() {
    let (_test, connections) = sample().await;
    assert_eq!(names_in(&connections, None).await, ["folder-1", "shop-12"]);
    assert_eq!(
        names_in(&connections, Some(folder_id(1))).await,
        ["folder-2", "shop-10", "folder-3"]
    );
    assert_eq!(
        names_in(&connections, Some(folder_id(2))).await,
        ["shop-11"]
    );
}

#[tokio::test]
async fn moving_puts_the_item_at_the_index() {
    let first = Item::Folder(folder_id(2));
    let middle = Item::Connection(connection_id(10));
    for (item, position, expected) in [
        (middle, -1, ["shop-10", "folder-2", "folder-3"]),
        (first, 0, ["folder-2", "shop-10", "folder-3"]),
        (first, 1, ["shop-10", "folder-2", "folder-3"]),
        (first, 2, ["shop-10", "folder-3", "folder-2"]),
        (first, LAST, ["shop-10", "folder-3", "folder-2"]),
        (middle, 0, ["shop-10", "folder-2", "folder-3"]),
        (middle, 2, ["folder-2", "folder-3", "shop-10"]),
    ] {
        let (_test, connections) = sample().await;
        let folder = Some(folder_id(1));
        connections
            .move_to(MoveItem {
                item,
                folder,
                position,
            })
            .await
            .unwrap();
        assert_eq!(names_in(&connections, folder).await, expected);
    }
}

#[tokio::test]
async fn moving_to_another_folder_takes_the_contents_along() {
    let (_test, connections) = sample().await;
    connections
        .move_to(MoveItem {
            item: Item::Folder(folder_id(2)),
            folder: None,
            position: 1,
        })
        .await
        .unwrap();
    assert_eq!(
        names_in(&connections, None).await,
        ["folder-1", "folder-2", "shop-12"]
    );
    assert_eq!(
        names_in(&connections, Some(folder_id(1))).await,
        ["shop-10", "folder-3"]
    );
    assert_eq!(
        names_in(&connections, Some(folder_id(2))).await,
        ["shop-11"]
    );
}

#[tokio::test]
async fn a_folder_cannot_go_inside_itself() {
    let (_test, connections) = sample().await;
    let child_of_child = Folder {
        parent: Some(folder_id(2)),
        ..folder(4)
    };
    connections.create_folder(child_of_child).await.unwrap();
    let before = connections.load_tree().await.unwrap();
    for target in [1, 2, 4] {
        let moved = connections
            .move_to(MoveItem {
                item: Item::Folder(folder_id(1)),
                folder: Some(folder_id(target)),
                position: 0,
            })
            .await;
        assert!(matches!(moved, Err(StoreError::FolderLoop)));
    }
    let own_parent = Folder {
        parent: Some(folder_id(5)),
        ..folder(5)
    };
    let created = connections.create_folder(own_parent).await;
    assert!(matches!(created, Err(StoreError::FolderLoop)));
    assert_eq!(connections.load_tree().await.unwrap(), before);
}

#[tokio::test]
async fn deleting_a_folder_moves_its_contents_to_its_parent() {
    let (_test, connections) = sample().await;
    connections.delete_folder(folder_id(2)).await.unwrap();
    assert_eq!(
        names_in(&connections, Some(folder_id(1))).await,
        ["shop-11", "shop-10", "folder-3"]
    );
    connections.delete_folder(folder_id(1)).await.unwrap();
    assert_eq!(
        names_in(&connections, None).await,
        ["shop-11", "shop-10", "folder-3", "shop-12"]
    );
}

#[tokio::test]
async fn a_failed_folder_deletion_changes_nothing() {
    let (test, connections) = sample().await;
    let before = connections.load_tree().await.unwrap();
    // SQLite notices only when the row itself is deleted, after everything else was moved.
    test.execute(
        "create table keeps (folder_id text references folders (id));
         insert into keeps select id from folders;",
    );
    let deleted = connections.delete_folder(folder_id(1)).await;
    assert!(matches!(deleted, Err(StoreError::Database(_))));
    assert_eq!(connections.load_tree().await.unwrap(), before);
}

#[tokio::test]
async fn renaming_changes_only_the_name() {
    let (_test, connections) = sample().await;
    let rename = RenameFolder {
        id: folder_id(2),
        name: "Activity".into(),
    };
    connections.rename_folder(rename).await.unwrap();
    assert_eq!(
        names_in(&connections, Some(folder_id(1))).await,
        ["Activity", "shop-10", "folder-3"]
    );
}

#[tokio::test]
async fn updating_a_connection_keeps_its_place() {
    let (_test, connections) = sample().await;
    let edited = Connection {
        name: "renamed".into(),
        environment: Environment::Production,
        folder: Some(folder_id(1)),
        ..connection(10)
    };
    connections.update(edited.clone()).await.unwrap();
    assert_eq!(
        connections.load(edited.id).await.unwrap(),
        Connection {
            position: 1,
            ..edited
        }
    );
}

#[tokio::test]
async fn updating_a_connection_can_move_it() {
    let (_test, connections) = sample().await;
    let edited = Connection {
        name: "renamed".into(),
        folder: Some(folder_id(2)),
        ..connection(10)
    };
    connections.update(edited).await.unwrap();
    assert_eq!(
        names_in(&connections, Some(folder_id(2))).await,
        ["shop-11", "renamed"]
    );
}

#[tokio::test]
async fn unknown_ids_are_not_found() {
    let (_test, connections) = sample().await;
    let rename = RenameFolder {
        id: folder_id(99),
        name: String::new(),
    };
    let to = MoveItem {
        item: Item::Connection(connection_id(99)),
        folder: None,
        position: 0,
    };
    for result in [
        connections.load(connection_id(99)).await.map(drop),
        connections.update(connection(99)).await,
        connections.delete(connection_id(99)).await,
        connections.rename_folder(rename).await,
        connections.delete_folder(folder_id(99)).await,
        connections.move_to(to).await,
    ] {
        assert!(matches!(result, Err(StoreError::NotFound)));
    }
}
