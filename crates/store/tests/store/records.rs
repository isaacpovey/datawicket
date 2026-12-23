use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{ConnectionId, RequestId, TabId},
    operation::Risk,
};
use datawicket_store::{
    Approval, ApprovalDecision, Area, Catalog, Catalogs, Connections, History, HistoryEntry,
    RunOutcome, SavedField, SavedObject, SavedQueries, SavedQuery, SavedQueryId, Setting,
    SettingKey, Settings, StoreError, Tab, TabKind, Tabs,
};
use time::{Duration, UtcOffset};
use uuid::Uuid;

use crate::support::{NOW, TestStore, agent_id, connection, connection_id};

fn entry(source: &str) -> HistoryEntry {
    HistoryEntry {
        connection: connection_id(1),
        agent: None,
        source: source.into(),
        started_at: NOW,
        took: std::time::Duration::from_millis(42),
        rows: 10,
        outcome: RunOutcome::Succeeded,
    }
}

fn tab(connection: Option<ConnectionId>) -> Tab<Vec<u32>> {
    Tab {
        id: TabId(Uuid::from_u128(1)),
        position: 0,
        connection,
        kind: TabKind("console".into()),
        text: "select 1".into(),
        state: vec![7, 9],
    }
}

fn query(connection: Option<ConnectionId>) -> SavedQuery {
    SavedQuery {
        id: SavedQueryId(Uuid::from_u128(1)),
        connection,
        name: "Revenue".into(),
        source: "select sum(total) from orders".into(),
        updated_at: NOW,
    }
}

#[tokio::test]
async fn history_keeps_the_last_ten_thousand_entries() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    history.record(entry("first")).await.unwrap();
    history.record(entry("second")).await.unwrap();
    test.execute(
        "with recursive filler (n) as (select 1 union all select n + 1 from filler where n < 9998)
         insert into history (connection_id, source, started_at, took_ms, rows, outcome)
         select connection_id, 'filler', started_at, took_ms, rows, outcome
         from filler join history on id = 1",
    );
    assert_eq!(history.load().await.unwrap().len(), 10_000);

    history.record(entry("newest")).await.unwrap();
    let entries = history.load().await.unwrap();
    assert_eq!(entries.len(), 10_000);
    assert_eq!(entries.first(), Some(&entry("newest")));
    assert_eq!(entries.last(), Some(&entry("second")));
}

#[tokio::test]
async fn deleting_a_connection_keeps_text_and_history() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let (history, tabs) = (
        History::new(test.store.clone()),
        Tabs::new(test.store.clone()),
    );
    let queries = SavedQueries::new(test.store.clone());
    let id = connection_id(1);
    connections.create(connection(1)).await.unwrap();
    let by_agent = HistoryEntry {
        agent: Some(agent_id(1)),
        ..entry("select 1")
    };
    history.record(by_agent.clone()).await.unwrap();
    tabs.save(tab(Some(id))).await.unwrap();
    queries.save(query(Some(id))).await.unwrap();

    connections.delete(id).await.unwrap();
    assert_eq!(history.load().await.unwrap(), [by_agent]);
    assert_eq!(tabs.load().await.unwrap(), [tab(None)]);
    assert_eq!(queries.load().await.unwrap(), [query(None)]);
}

#[tokio::test]
async fn approvals_load_from_a_time_in_any_offset() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let decided = |number, decided_at| Approval {
        id: RequestId(Uuid::from_u128(number)),
        agent: agent_id(1),
        connection: connection_id(1),
        source: "update orders set status = 'paid' where id = 1".into(),
        reason: "fix a stuck order".into(),
        risk: Risk::Change,
        asked_at: NOW,
        decided_at,
        decision: ApprovalDecision::Approved,
    };
    let west = UtcOffset::from_hms(-8, 0, 0).unwrap();
    let early = decided(1, NOW + Duration::HOUR);
    let late = decided(2, (NOW + Duration::hours(3)).to_offset(west));
    for approval in [&early, &late] {
        history.record_approval(approval.clone()).await.unwrap();
    }
    assert_eq!(
        history.load_approvals(NOW).await.unwrap(),
        [late.clone(), early]
    );
    assert_eq!(
        history
            .load_approvals(NOW + Duration::hours(2))
            .await
            .unwrap(),
        [late]
    );
}

#[tokio::test]
async fn saving_again_replaces() {
    let test = TestStore::new().await;
    let (tabs, queries) = (
        Tabs::new(test.store.clone()),
        SavedQueries::new(test.store.clone()),
    );
    let renamed = SavedQuery {
        name: "Revenue by country".into(),
        ..query(None)
    };
    queries.save(query(None)).await.unwrap();
    queries.save(renamed.clone()).await.unwrap();
    assert_eq!(queries.load().await.unwrap(), [renamed]);

    let typed = Tab {
        text: "select 2".into(),
        ..tab(None)
    };
    tabs.save(tab(None)).await.unwrap();
    tabs.save(typed.clone()).await.unwrap();
    assert_eq!(tabs.load().await.unwrap(), [typed]);

    tabs.delete(tab(None).id).await.unwrap();
    assert_eq!(tabs.load::<Vec<u32>>().await.unwrap(), []);
    queries.delete(query(None).id).await.unwrap();
    assert_eq!(queries.load().await.unwrap(), []);
}

#[tokio::test]
async fn the_last_catalog_of_each_connection_is_kept() {
    let test = TestStore::new().await;
    let catalogs = Catalogs::new(test.store.clone());
    Connections::new(test.store.clone())
        .create(connection(1))
        .await
        .unwrap();
    let old = Catalog {
        connection: connection_id(1),
        objects: vec![],
        fetched_at: NOW,
    };
    let new = Catalog {
        objects: vec![SavedObject {
            object: ObjectRef {
                kind: ObjectKind::Table,
                path: ["shop", "public", "orders"].map(String::from).to_vec(),
            },
            fields: vec![SavedField {
                path: vec!["total".into()],
                types: vec!["numeric".into()],
            }],
        }],
        fetched_at: NOW + Duration::DAY,
        ..old
    };
    catalogs.save(old).await.unwrap();
    catalogs.save(new.clone()).await.unwrap();
    assert_eq!(catalogs.load().await.unwrap(), [new]);
}

#[tokio::test]
async fn settings_keep_their_type() {
    const WIDTH: SettingKey = SettingKey("sidebar_width");
    let test = TestStore::new().await;
    let settings = Settings::new(test.store.clone());
    assert_eq!(settings.load::<u32>(WIDTH).await.unwrap(), None);
    for value in [248, 300] {
        settings.save(Setting { key: WIDTH, value }).await.unwrap();
        assert_eq!(settings.load(WIDTH).await.unwrap(), Some(value));
    }
    let wrong_type = settings.load::<String>(WIDTH).await;
    assert!(matches!(wrong_type, Err(StoreError::Database(_))));
}

#[tokio::test]
async fn changes_name_every_area_that_changed() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let mut changes = test.store.changes();

    connections.create(connection(1)).await.unwrap();
    assert_eq!(changes.try_recv().unwrap(), Area::Connections);

    connections.load_tree().await.unwrap();
    connections.create(connection(1)).await.unwrap_err();
    assert!(changes.is_empty());

    connections.delete(connection_id(1)).await.unwrap();
    let deleted: Vec<_> = std::iter::from_fn(|| changes.try_recv().ok()).collect();
    assert_eq!(
        deleted,
        [
            Area::Connections,
            Area::Agents,
            Area::SavedQueries,
            Area::Tabs,
            Area::Catalogs
        ]
    );
}
