use datawicket_access::Levels;
use datawicket_core::{connection::Environment, operation::Risk};
use datawicket_store::{
    AccessLevels, AgentUse, Agents, Area, Catalogs, Connections, GrantId, History, Item, MoveItem,
    NewGrant, RenameFolder, SavedQueries, Setting, SettingKey, Settings, TabChange, Tabs,
};
use tokio::sync::broadcast::Receiver;

use crate::{
    records::{approval, catalog, entry, query, tab},
    support::{NOW, TestStore, agent, agent_id, connection, connection_id, folder, folder_id},
};

fn announced(changes: &mut Receiver<Area>) -> Vec<Area> {
    std::iter::from_fn(|| changes.try_recv().ok()).collect()
}

#[tokio::test]
async fn every_change_to_the_tree_announces_connections() {
    let test = TestStore::new().await;
    let mut changes = test.store.changes();
    let connections = Connections::new(test.store.clone());
    let rename = RenameFolder {
        id: folder_id(1),
        name: "Shop".into(),
    };
    let to = MoveItem {
        item: Item::Connection(connection_id(1)),
        folder: Some(folder_id(1)),
        position: 0,
    };
    let levels = AccessLevels {
        connection: connection_id(1),
        levels: Levels::for_environment(Environment::Staging),
    };
    for written in [
        connections.create_folder(folder(1)).await,
        connections.rename_folder(rename).await,
        connections.create(connection(1)).await,
        connections.move_to(to).await,
        connections.delete_folder(folder_id(1)).await,
    ] {
        written.unwrap();
        assert_eq!(changes.try_recv(), Ok(Area::Connections));
    }
    assert!(changes.is_empty());

    // These can end temporary grants.
    let both = [Area::Connections, Area::Agents];
    connections.set_levels(levels).await.unwrap();
    assert_eq!(announced(&mut changes), both);
    connections.update(connection(1)).await.unwrap();
    assert_eq!(announced(&mut changes), both);

    connections.delete(connection_id(1)).await.unwrap();
    assert_eq!(
        announced(&mut changes),
        [
            Area::Connections,
            Area::Agents,
            Area::SavedQueries,
            Area::Tabs,
            Area::Catalogs
        ]
    );
}

#[tokio::test]
async fn every_change_to_an_agent_announces_agents() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    let mut changes = test.store.changes();
    let agents = Agents::new(test.store.clone());
    let id = GrantId {
        agent: agent_id(1),
        connection: connection_id(1),
    };
    let grant = NewGrant {
        agent: id.agent,
        connection: connection(1),
        up_to: Risk::Change,
        until: NOW,
    };
    let used = AgentUse {
        agent: agent_id(1),
        at: NOW,
    };
    agents.save(agent(1, &[])).await.unwrap();
    assert_eq!(announced(&mut changes), [Area::Agents]);
    // This happens all the time and changes nothing about what an agent may do.
    agents.mark_used(used).await.unwrap();
    assert_eq!(announced(&mut changes), [Area::AgentUse]);
    for written in [
        agents.save(agent(1, &[connection_id(1)])).await,
        agents.save_temporary_grant(grant).await,
        agents.delete_temporary_grant(id).await,
        agents.delete_temporary_grants().await,
        agents.delete(agent_id(1)).await,
    ] {
        written.unwrap();
        assert_eq!(changes.try_recv(), Ok(Area::Agents));
    }
    assert!(changes.is_empty());
}

#[tokio::test]
async fn other_writes_announce_their_own_area() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    let mut changes = test.store.changes();
    let history = History::new(test.store.clone());
    let queries = SavedQueries::new(test.store.clone());
    let tabs = Tabs::new(test.store.clone());
    let setting = Setting {
        key: SettingKey("sidebar_width"),
        value: 248,
    };
    for (written, area) in [
        (history.record(entry("select 1")).await, Area::History),
        (
            history.record_approval(approval(1, NOW)).await,
            Area::History,
        ),
        (queries.add(query(None)).await, Area::SavedQueries),
        (queries.delete(query(None).id).await, Area::SavedQueries),
        (
            tabs.apply(vec![TabChange::Save(tab(None))]).await,
            Area::Tabs,
        ),
        (
            tabs.apply(vec![TabChange::<Vec<u32>>::Delete(tab(None).id)])
                .await,
            Area::Tabs,
        ),
        (
            Catalogs::new(test.store.clone())
                .save(catalog(1, "orders"))
                .await,
            Area::Catalogs,
        ),
        (
            Catalogs::new(test.store.clone())
                .forget(connection_id(1))
                .await,
            Area::Catalogs,
        ),
        (
            Settings::new(test.store.clone()).save(setting).await,
            Area::Settings,
        ),
    ] {
        written.unwrap();
        assert_eq!(changes.try_recv(), Ok(area));
    }
    assert!(changes.is_empty());
}

#[tokio::test]
async fn reads_and_failed_writes_announce_nothing() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    let changes = test.store.changes();
    connections.load_tree().await.unwrap();
    connections.create(connection(1)).await.unwrap_err();
    assert!(changes.is_empty());
}
