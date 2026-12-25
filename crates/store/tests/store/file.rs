use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::Path,
};

use datawicket_access::Levels;
use datawicket_core::{
    connection::{Connection, Environment},
    operation::Risk,
};
use datawicket_store::{
    AccessLevels, Agent, Agents, Checked, ConnectionTree, Connections, History, HistoryEntry,
    NewGrant, SavedQueries, SavedQuery, StoreError,
};
use tempfile::TempDir;

use crate::{
    records::{entry, query},
    support::{
        NOW, TestStore, agent, agent_id, connection, connection_id, folder, folder_id, open,
    },
};

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn only_the_owner_can_read_the_files() {
    let test = TestStore::new().await;
    Connections::new(test.store.clone())
        .create(connection(1))
        .await
        .unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let file = test.path.with_file_name(format!("datawicket.db{suffix}"));
        assert_eq!(mode(&file), 0o600, "{suffix}");
    }
}

#[tokio::test]
async fn a_file_others_can_read_is_closed_to_them() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("datawicket.db");
    fs::write(&path, []).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
    open(&path).await.unwrap();
    assert_eq!(mode(&path), 0o600);
}

#[tokio::test]
async fn the_file_uses_wal() {
    let test = TestStore::new().await;
    let mode: String = rusqlite::Connection::open(&test.path)
        .unwrap()
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[tokio::test]
async fn a_file_from_a_newer_version_is_refused() {
    let test = TestStore::new().await;
    test.execute("pragma user_version = 1000");
    assert!(matches!(
        open(&test.path).await,
        Err(StoreError::NewerVersion)
    ));
}

#[tokio::test]
async fn opening_again_ends_temporary_grants_and_keeps_agents() {
    let test = TestStore::new().await;
    let expected = agent(1, &[connection_id(1)]);
    Connections::new(test.store.clone())
        .create(connection(1))
        .await
        .unwrap();
    let agents = Agents::new(test.store.clone());
    agents.save(expected.clone()).await.unwrap();
    let grant = NewGrant {
        agent: agent_id(1),
        connection: connection(1),
        up_to: Risk::Change,
        until: NOW,
    };
    agents.save_temporary_grant(grant).await.unwrap();

    let agents = Agents::new(open(&test.path).await.unwrap());
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(expected)]
    );
}

/// The fixture was written by the first version of this crate and must never be made again.
/// If a seal in it stops matching, every user loses their connections and has to approve every
/// agent again.
#[tokio::test]
async fn a_file_made_by_migration_1_still_loads() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("datawicket.db");
    fs::write(&path, include_bytes!("../fixtures/migration_1.db")).unwrap();
    let store = open(&path).await.unwrap();

    let connections = Connections::new(store.clone());
    assert_eq!(
        connections.load_tree().await.unwrap(),
        ConnectionTree {
            folders: vec![folder(1)],
            connections: vec![Checked::Trusted(Connection {
                folder: Some(folder_id(1)),
                ..connection(1)
            })],
        }
    );
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(AccessLevels {
            connection: connection_id(1),
            levels: Levels::for_environment(Environment::Staging),
        })]
    );
    assert_eq!(
        Agents::new(store).load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            signer: None,
            ..agent(1, &[connection_id(1)])
        })]
    );
}

#[tokio::test]
async fn runs_and_queries_from_before_databases_were_kept_have_none() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("datawicket.db");
    fs::write(&path, include_bytes!("../fixtures/migration_1.db")).unwrap();
    let connection = connection_id(1);
    let (run, saved) = (entry("db.carts.find()"), query(Some(connection)));
    let id = connection.0;
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(&format!(
            "delete from history;
             delete from saved_queries;
             insert into history values
                 (1, '{id}', null, '{}', 0, 42, 10, 'succeeded');
             insert into saved_queries values ('{}', '{id}', '{}', '{}', 0);",
            run.source, saved.id.0, saved.name, saved.source
        ))
        .unwrap();
    let store = open(&path).await.unwrap();
    let expected = HistoryEntry {
        database: None,
        ..run
    };
    assert!(History::new(store.clone()).load().await.unwrap() == [expected]);
    let expected = SavedQuery {
        database: None,
        ..saved
    };
    assert!(SavedQueries::new(store).load().await.unwrap() == [expected]);
}
