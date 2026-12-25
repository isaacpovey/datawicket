//! Someone who can write the file can change its tables too, and needs no key for that.

use datawicket_access::{Effect, Levels};
use datawicket_core::connection::Environment;
use datawicket_store::{AccessLevels, Agent, Agents, Checked, Connections, StoreError};

use crate::support::{TestStore, agent, agent_id, connection, connection_id};

/// The table takes a second row for a connection, and the old one stays.
const NO_KEY: &str = "
    create table copied as select * from access_levels;
    drop table access_levels;
    alter table copied rename to access_levels;";

/// Each agent is there twice, but the index that finds one by its id knows one of them only.
const HIDDEN_COPY: &str = "
    pragma foreign_keys = off;
    create table copied as select * from agents;
    drop table agents;
    alter table copied rename to agents;
    create unique index by_id on agents (id);
    create table kept as select * from sqlite_schema where name = 'by_id';
    pragma writable_schema = on;
    delete from sqlite_schema where name = 'by_id';
    pragma writable_schema = reset;
    insert into agents select * from agents;
    pragma writable_schema = on;
    insert into sqlite_schema select * from kept;
    pragma writable_schema = reset;";

fn levels(environment: Environment) -> AccessLevels {
    AccessLevels {
        connection: connection_id(1),
        levels: Levels::for_environment(environment),
    }
}

async fn sample() -> (TestStore, Connections, Agents) {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let agents = Agents::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    agents.save(agent(1, &[connection_id(1)])).await.unwrap();
    (test, connections, agents)
}

#[tokio::test]
async fn levels_that_leave_the_old_ones_behind_are_not_saved() {
    let (test, connections, _agents) = sample().await;
    test.execute(NO_KEY);
    let denied = AccessLevels {
        connection: connection_id(1),
        levels: Levels {
            read: Effect::Deny,
            change: Effect::Deny,
            high: Effect::Deny,
        },
    };
    let set = connections.set_levels(denied).await;
    assert!(matches!(set, Err(StoreError::NotKept)), "{set:?}");
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(levels(Environment::Staging))]
    );
}

#[tokio::test]
async fn two_sealed_rows_for_one_thing_are_not_trusted() {
    let (test, connections, agents) = sample().await;
    test.execute(NO_KEY);
    test.execute("insert into access_levels select * from access_levels");
    test.execute(HIDDEN_COPY);
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Tampered(connection_id(1))]
    );
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Tampered(agent_id(1))]
    );
}

#[tokio::test]
async fn an_agent_that_has_a_copy_is_not_taken_for_removed_blocked_or_changed() {
    let blocked = Agent {
        blocked: true,
        ..agent(1, &[])
    };
    for change in [None, Some(agent(1, &[])), Some(blocked)] {
        let (test, _connections, agents) = sample().await;
        test.execute(HIDDEN_COPY);
        let changed = match change {
            None => agents.delete(agent_id(1)).await,
            Some(agent) => agents.save(agent).await,
        };
        assert!(matches!(changed, Err(StoreError::NotKept)), "{changed:?}");
        let left = agents.load_agents().await.unwrap();
        assert_eq!(left, [Checked::Tampered(agent_id(1))]);
    }
}
