use datawicket_access::{Effect, Levels, TemporaryGrant};
use datawicket_core::{
    connection::{Connection, Environment, Tls},
    operation::Risk,
};
use datawicket_store::{
    AccessLevels, Agent, AgentUse, Agents, Checked, Connections, GrantId, Item, MoveItem, NewGrant,
    Setting, SettingKey, Settings, StoreError,
};
use time::Duration;

use crate::support::{
    NOW, TestStore, agent, agent_id, connection, connection_id, folder, folder_id,
};

/// Agent 1 may see connection 1 but not connection 2, and has a grant on connection 1.
async fn sample() -> (TestStore, Connections, Agents) {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let agents = Agents::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    connections.create(connection(2)).await.unwrap();
    agents.save(agent(1, &[connection_id(1)])).await.unwrap();
    agents.save_temporary_grant(new_grant()).await.unwrap();
    (test, connections, agents)
}

fn grant() -> TemporaryGrant {
    TemporaryGrant {
        agent: agent_id(1),
        connection: connection_id(1),
        up_to: Risk::Change,
        until: NOW + Duration::HOUR,
    }
}

fn new_grant() -> NewGrant {
    NewGrant {
        agent: agent_id(1),
        connection: connection(1),
        up_to: Risk::Change,
        until: NOW + Duration::HOUR,
    }
}

fn staging(number: u128) -> AccessLevels {
    AccessLevels {
        connection: connection_id(number),
        levels: Levels::for_environment(Environment::Staging),
    }
}

#[tokio::test]
async fn untouched_rows_are_trusted() {
    let (_test, connections, agents) = sample().await;
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(agent(1, &[connection_id(1)]))]
    );
    assert_eq!(
        agents.load_temporary_grants().await.unwrap(),
        [Checked::Trusted(grant())]
    );
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [1, 2].map(|number| Checked::Trusted(staging(number)))
    );
}

#[tokio::test]
async fn a_connection_changed_with_plain_sql_cannot_be_opened() {
    for change in [
        "name = 'shop-local'",
        "engine = 'mongodb'",
        "environment = 'development'",
        "environment = 'anything'",
        "spec = replace(spec, 'db.example.com', 'db.example.net')",
        "spec = replace(spec, '5432', '5433')",
        "spec = replace(spec, '\"profile\":\"shop\"', '\"profile\":\"other\"')",
        "spec = replace(spec, '\"kind\":\"direct\"',
             '\"kind\":\"ssh\",\"host\":\"example.net\",\"port\":22,\"user\":\"a\",\"key\":null')",
        "spec = replace(spec, '{\"mode\":\"verified\",\"root_certificate\":null}',
             '{\"mode\":\"off\"}')",
        "spec = ' ' || spec",
        "spec = 'not json'",
        "seal = x''",
        "seal = (select seal from access_levels where connection_id = connections.id)",
        "(name, spec, seal) =
             (select name, spec, seal from connections as other where other.id <> connections.id)",
    ] {
        let (test, connections, _agents) = sample().await;
        test.execute(&format!(
            "update connections set {change} where id = '{}'",
            connection_id(1).0
        ));
        let loaded = connections.load(connection_id(1)).await;
        assert!(matches!(loaded, Err(StoreError::Tampered)), "{change}");
        let tree = connections.load_tree().await.unwrap();
        assert!(
            matches!(
                tree.connections.as_slice(),
                [Checked::Trusted(_), Checked::Tampered(id)]
                | [Checked::Tampered(id), Checked::Trusted(_)] if *id == connection_id(1)
            ),
            "{change}"
        );
    }
}

#[tokio::test]
async fn an_agent_changed_with_plain_sql_is_tampered() {
    let second = connection_id(2).0;
    for sql in [
        &format!("insert into agent_connections select id, '{second}' from agents"),
        "pragma foreign_keys = off;
         insert into agent_connections select id, 'not an id' from agents",
        "delete from agent_connections",
        "update agents set name = 'Codex'",
        "update agents set identity = replace(identity, 'TEAM123456', 'TEAM654321')",
        "update agents set identity = 'not json'",
        "update agents set signer = 'Another Ltd'",
        "update agents set signer = null",
        "update agents set created_at = created_at + 1",
        "update agents set last_used_at = last_used_at + 1",
        "update agents set blocked = 1",
        "update agents set seal = x''",
        "update agents set seal = (select seal from temporary_grants)",
    ] {
        let (test, _connections, agents) = sample().await;
        test.execute(sql);
        assert_eq!(
            agents.load_agents().await.unwrap(),
            [Checked::Tampered(agent_id(1))],
            "{sql}"
        );
    }
}

#[tokio::test]
async fn an_agent_without_a_signer_cannot_be_given_one_with_plain_sql() {
    let (test, _connections, agents) = sample().await;
    let unsigned = Agent {
        signer: None,
        ..agent(1, &[])
    };
    agents.save(unsigned.clone()).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(unsigned)]
    );
    test.execute("update agents set signer = 'Example Ltd'");
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Tampered(agent_id(1))]
    );
}

#[tokio::test]
async fn levels_changed_with_plain_sql_are_tampered() {
    for sql in [
        "update access_levels set read = 'deny' where connection_id = :first",
        "update access_levels set change = 'allow' where connection_id = :first",
        "update access_levels set high = 'allow' where connection_id = :first",
        "update access_levels set high = 'anything' where connection_id = :first",
        "delete from access_levels where connection_id = :first",
        "update access_levels set seal =
             (select seal from access_levels where connection_id <> :first)
         where connection_id = :first",
    ] {
        let (test, connections, _agents) = sample().await;
        test.execute(&sql.replace(":first", &format!("'{}'", connection_id(1).0)));
        assert_eq!(
            connections.load_levels().await.unwrap(),
            [
                Checked::Tampered(connection_id(1)),
                Checked::Trusted(staging(2))
            ],
            "{sql}"
        );
    }
}

#[tokio::test]
async fn a_temporary_grant_changed_with_plain_sql_is_tampered() {
    let second = connection_id(2);
    let id = GrantId {
        agent: agent_id(1),
        connection: connection_id(1),
    };
    let moved = GrantId {
        connection: second,
        ..id
    };
    for (sql, expected) in [
        ("update temporary_grants set up_to = 'high'", id),
        ("update temporary_grants set until = until + 1", id),
        (
            &format!("update temporary_grants set connection_id = '{}'", second.0),
            moved,
        ),
    ] {
        let (test, _connections, agents) = sample().await;
        test.execute(sql);
        assert_eq!(
            agents.load_temporary_grants().await.unwrap(),
            [Checked::Tampered(expected)],
            "{sql}"
        );
    }
}

#[tokio::test]
async fn routine_updates_do_not_repair_a_broken_seal() {
    let (test, connections, agents) = sample().await;
    test.execute("update agents set blocked = 1");

    let used = AgentUse {
        agent: agent_id(1),
        at: NOW,
    };
    let marked = agents.mark_used(used).await;
    assert!(matches!(marked, Err(StoreError::Tampered)));
    connections.delete(connection_id(1)).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Tampered(agent_id(1))]
    );
}

/// SQLite sees another row, but the app would read the same id and could delete the wrong one.
#[tokio::test]
async fn an_id_written_in_another_way_is_refused() {
    let (test, connections, _agents) = sample().await;
    test.execute(
        "insert into connections
         select replace(id, '-', ''), folder_id, position, 'copy', engine, environment, spec, seal
         from connections",
    );
    let tree = connections.load_tree().await;
    assert!(matches!(tree, Err(StoreError::Database(_))));
}

#[tokio::test]
async fn moving_a_connection_does_not_repair_its_broken_seal() {
    let (test, connections, _agents) = sample().await;
    test.execute("update connections set name = 'shop-local'");
    let to = MoveItem {
        item: Item::Connection(connection_id(1)),
        folder: None,
        position: 0,
    };
    connections.move_to(to).await.unwrap();
    assert_eq!(
        connections.load_tree().await.unwrap().connections,
        [1, 2].map(|number| Checked::Tampered(connection_id(number)))
    );
}

#[tokio::test]
async fn saving_a_tampered_connection_replaces_everything_it_reaches() {
    let (test, connections, _agents) = sample().await;
    test.execute("update connections set name = 'shop-local', engine = 'x', spec = '{}'");
    let chosen = Connection {
        tls: Tls::Unverified,
        ..connection(1)
    };
    connections.update(chosen.clone()).await.unwrap();
    let loaded = connections.load(connection_id(1)).await.unwrap();
    assert_eq!(
        loaded,
        Connection {
            position: loaded.position,
            ..chosen
        }
    );
}

#[tokio::test]
async fn setting_access_again_replaces_a_tampered_row() {
    let (test, connections, agents) = sample().await;
    test.execute("update agents set blocked = 1; update access_levels set high = 'allow'");

    let chosen = agent(1, &[connection_id(2)]);
    agents.save(chosen.clone()).await.unwrap();
    for number in [1, 2] {
        connections.set_levels(staging(number)).await.unwrap();
    }
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(chosen)]
    );
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [1, 2].map(|number| Checked::Trusted(staging(number)))
    );
}

#[tokio::test]
async fn deleting_a_connection_takes_it_from_agents_who_stay_trusted() {
    let (_test, connections, agents) = sample().await;
    agents
        .save(agent(1, &[connection_id(1), connection_id(2)]))
        .await
        .unwrap();
    connections.delete(connection_id(1)).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(agent(1, &[connection_id(2)]))]
    );
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(staging(2))]
    );
}

#[tokio::test]
async fn marking_an_agent_used_changes_only_that() {
    let (_test, _connections, agents) = sample().await;
    let at = NOW + Duration::DAY;
    let used = AgentUse {
        agent: agent_id(1),
        at,
    };
    agents.mark_used(used).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            last_used_at: at,
            ..agent(1, &[connection_id(1)])
        })]
    );
    assert_eq!(
        agents.load_temporary_grants().await.unwrap(),
        [Checked::Trusted(grant())]
    );
}

#[tokio::test]
async fn a_grant_ends_when_its_connection_changes() {
    let same = connection(1);
    for (changed, stays) in [
        (same.clone(), true),
        (
            Connection {
                position: 7,
                ..same.clone()
            },
            true,
        ),
        (
            Connection {
                name: "other".into(),
                ..same.clone()
            },
            false,
        ),
        (
            Connection {
                environment: Environment::Production,
                ..same.clone()
            },
            false,
        ),
        (
            Connection {
                tls: Tls::Off,
                ..same
            },
            false,
        ),
    ] {
        let (_test, connections, agents) = sample().await;
        connections.update(connection(2)).await.unwrap();
        connections.update(changed).await.unwrap();
        let left = agents.load_temporary_grants().await.unwrap();
        assert_eq!(left.len(), usize::from(stays));
    }
}

#[tokio::test]
async fn a_grant_does_not_survive_a_connection_changed_with_plain_sql() {
    let (test, connections, agents) = sample().await;
    test.execute("update connections set name = 'other'");
    connections.update(connection(1)).await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
}

#[tokio::test]
async fn moving_a_connection_keeps_its_grants() {
    let (_test, connections, agents) = sample().await;
    connections.create_folder(folder(1)).await.unwrap();
    let to = MoveItem {
        item: Item::Connection(connection_id(1)),
        folder: Some(folder_id(1)),
        position: 0,
    };
    connections.move_to(to).await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_grant_does_not_come_back_with_the_access() {
    let allowed = agent(1, &[connection_id(1)]);
    let blocked = Agent {
        blocked: true,
        ..allowed.clone()
    };
    for (between, stays) in [
        (allowed.clone(), true),
        (blocked, false),
        (agent(1, &[connection_id(2)]), false),
    ] {
        let (_test, _connections, agents) = sample().await;
        agents.save(between).await.unwrap();
        agents.save(allowed.clone()).await.unwrap();
        let left = agents.load_temporary_grants().await.unwrap();
        assert_eq!(left.len(), usize::from(stays));
    }
}

#[tokio::test]
async fn a_grant_is_for_the_connection_and_agent_that_were_allowed() {
    let (_test, connections, agents) = sample().await;
    let id = GrantId {
        agent: agent_id(1),
        connection: connection_id(1),
    };
    agents.delete_temporary_grant(id).await.unwrap();
    let blocked = Agent {
        blocked: true,
        ..agent(1, &[connection_id(1)])
    };
    let renamed = Connection {
        name: "other".into(),
        ..connection(1)
    };
    let moved = Connection {
        position: 7,
        ..connection(1)
    };
    for (saved, seen, is_fine) in [
        (agent(1, &[]), connection(1), false),
        (blocked, connection(1), false),
        (agent(1, &[connection_id(1)]), renamed.clone(), false),
        (agent(1, &[connection_id(1)]), moved, true),
    ] {
        agents.save(saved).await.unwrap();
        let grant = NewGrant {
            connection: seen,
            ..new_grant()
        };
        let granted = agents.save_temporary_grant(grant).await;
        assert_eq!(granted.is_ok(), is_fine);
        let kept = agents.load_temporary_grants().await.unwrap();
        assert_eq!(kept.len(), usize::from(is_fine));
    }
    connections.update(renamed).await.unwrap();
    let late = agents.save_temporary_grant(new_grant()).await;
    assert!(matches!(late, Err(StoreError::NotFound)));
}

#[tokio::test]
async fn deleting_an_agent_ends_its_grants() {
    let (_test, _connections, agents) = sample().await;
    agents.delete(agent_id(1)).await.unwrap();
    assert_eq!(agents.load_agents().await.unwrap(), []);
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
}

#[tokio::test]
async fn a_temporary_grant_can_be_replaced_and_stopped() {
    let (_test, _connections, agents) = sample().await;
    let longer = TemporaryGrant {
        until: NOW + Duration::DAY,
        ..grant()
    };
    let new = NewGrant {
        until: longer.until,
        ..new_grant()
    };
    agents.save_temporary_grant(new).await.unwrap();
    assert_eq!(
        agents.load_temporary_grants().await.unwrap(),
        [Checked::Trusted(longer)]
    );
    let id = GrantId {
        agent: agent_id(1),
        connection: connection_id(1),
    };
    agents.delete_temporary_grant(id).await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
}

#[tokio::test]
async fn levels_start_from_the_environment_and_then_stay() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let production = Connection {
        environment: Environment::Production,
        ..connection(1)
    };
    connections.create(production).await.unwrap();
    let expected = AccessLevels {
        connection: connection_id(1),
        levels: Levels::for_environment(Environment::Production),
    };
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(expected)]
    );

    let development = Connection {
        environment: Environment::Development,
        ..connection(1)
    };
    connections.update(development).await.unwrap();
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(expected)]
    );

    let edited = AccessLevels {
        levels: Levels {
            read: Effect::Allow,
            ..expected.levels
        },
        ..expected
    };
    connections.set_levels(edited).await.unwrap();
    assert_eq!(
        connections.load_levels().await.unwrap(),
        [Checked::Trusted(edited)]
    );
}

#[tokio::test]
async fn an_agent_used_a_moment_ago_is_not_marked_again() {
    let (_test, _connections, agents) = sample().await;
    let used = |at| AgentUse {
        agent: agent_id(1),
        at,
    };
    let later = NOW + Duration::DAY;
    // The last two are of callers that read the agent before the first one was written.
    for at in [later, later + Duration::MINUTE, NOW + Duration::HOUR] {
        agents.mark_used(used(at)).await.unwrap();
    }
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            last_used_at: later,
            ..agent(1, &[connection_id(1)])
        })]
    );
}

#[tokio::test]
async fn changing_the_access_of_a_connection_ends_its_grants() {
    let (_test, connections, agents) = sample().await;
    connections.set_levels(staging(2)).await.unwrap();
    let grants = agents.load_temporary_grants().await.unwrap();
    assert_eq!(grants, [Checked::Trusted(grant())]);
    connections.set_levels(staging(1)).await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
}

#[tokio::test]
async fn all_grants_can_be_ended_at_once() {
    let (_test, connections, agents) = sample().await;
    connections.create(connection(3)).await.unwrap();
    agents.save(agent(2, &[connection_id(3)])).await.unwrap();
    let other = NewGrant {
        agent: agent_id(2),
        connection: connection(3),
        ..new_grant()
    };
    agents.save_temporary_grant(other).await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap().len(), 2);
    agents.delete_temporary_grants().await.unwrap();
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
}

/// As after an update of the app that writes the same identity in another way.
#[tokio::test]
async fn marking_an_agent_used_keeps_its_identity_as_saved() {
    let (test, _connections, agents) = sample().await;
    test.execute(
        r#"update agents set
               identity = replace(identity, '{"kind"', '{ "kind"'),
               seal = cast(replace(cast(seal as text), '{\"kind\"', '{ \"kind\"') as blob)"#,
    );
    let used = AgentUse {
        agent: agent_id(1),
        at: NOW + Duration::DAY,
    };
    agents.mark_used(used).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            last_used_at: used.at,
            ..agent(1, &[connection_id(1)])
        })]
    );
}

#[tokio::test]
async fn marking_an_agent_used_ignores_other_agents() {
    let (test, _connections, agents) = sample().await;
    agents.save(agent(2, &[])).await.unwrap();
    test.execute(&format!(
        "update agents set id = 'unreadable' where id = '{}'",
        agent_id(2).0
    ));
    let used = AgentUse {
        agent: agent_id(1),
        at: NOW + Duration::DAY,
    };
    agents.mark_used(used).await.unwrap();
    test.execute("delete from agents where id = 'unreadable'");
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            last_used_at: used.at,
            ..agent(1, &[connection_id(1)])
        })]
    );
}

fn in_production(number: u128) -> Connection {
    Connection {
        environment: Environment::Production,
        ..connection(number)
    }
}

#[tokio::test]
async fn an_agent_is_let_in_to_what_the_person_was_shown_or_not_at_all() {
    let moved = Connection {
        position: 7,
        ..connection(1)
    };
    let outside = "update connections set name = 'other'";
    for (shown, sql, is_same) in [
        (moved, "", true),
        (in_production(1), "", false),
        (connection(3), "", false),
        (connection(1), outside, false),
    ] {
        let (test, _connections, agents) = sample().await;
        test.execute(sql);
        let shown = vec![connection(2), shown];
        let let_in = agents.let_in(agent(2, &[]), shown).await;
        let saved = agents.load_agents().await.unwrap();
        let expected = agent(2, &[connection_id(1), connection_id(2)]);
        assert_eq!(saved.contains(&Checked::Trusted(expected)), is_same);
        assert_eq!(saved.len(), 1 + usize::from(is_same));
        match is_same {
            true => let_in.unwrap(),
            false => assert!(matches!(let_in, Err(StoreError::ChangedMeanwhile))),
        }
    }
}

#[tokio::test]
async fn an_agent_sees_more_and_less_and_keeps_the_rest() {
    let (_test, _connections, agents) = sample().await;
    let later = NOW + Duration::DAY;
    let used = AgentUse {
        agent: agent_id(1),
        at: later,
    };
    agents.mark_used(used).await.unwrap();
    agents.show(agent_id(1), connection(2)).await.unwrap();
    agents.hide(agent_id(1), connection_id(1)).await.unwrap();
    assert_eq!(
        agents.load_agents().await.unwrap(),
        [Checked::Trusted(Agent {
            last_used_at: later,
            ..agent(1, &[connection_id(2)])
        })]
    );
    let other = agents.show(agent_id(1), in_production(1)).await;
    assert!(matches!(other, Err(StoreError::ChangedMeanwhile)));
}

#[tokio::test]
async fn a_tick_does_not_bring_an_agent_back() {
    let blocked = Agent {
        blocked: true,
        ..agent(1, &[])
    };
    for sql in ["delete from agents", "update agents set name = 'Codex'", ""] {
        let (test, _connections, agents) = sample().await;
        agents.save(blocked.clone()).await.unwrap();
        test.execute(sql);
        let before = agents.load_agents().await.unwrap();
        let changes = [
            agents.show(agent_id(1), connection(1)).await,
            agents.hide(agent_id(1), connection_id(1)).await,
        ];
        assert!(changes.iter().all(Result::is_err), "{sql}");
        assert_eq!(agents.load_agents().await.unwrap(), before, "{sql}");
    }
}

#[tokio::test]
async fn levels_are_for_the_environment_that_was_shown() {
    let (_test, connections, agents) = sample().await;
    let open = AccessLevels {
        connection: connection_id(1),
        levels: Levels::for_environment(Environment::Development),
    };
    connections.update(in_production(1)).await.unwrap();
    let late = connections
        .set_levels_as_shown(open, Environment::Staging)
        .await;
    assert!(matches!(late, Err(StoreError::ChangedMeanwhile)));
    let levels = connections.load_levels().await.unwrap();
    assert_eq!(levels[0], Checked::Trusted(staging(1)));

    let grant = NewGrant {
        connection: in_production(1),
        ..new_grant()
    };
    agents.save_temporary_grant(grant).await.unwrap();
    for (levels, grants) in [(staging(1), 1), (open, 0)] {
        let set = connections.set_levels_as_shown(levels, Environment::Production);
        set.await.unwrap();
        let saved = connections.load_levels().await.unwrap();
        assert_eq!(saved[0], Checked::Trusted(levels));
        let left = agents.load_temporary_grants().await.unwrap();
        assert_eq!(left.len(), grants);
    }
}

/// Puts back every row about agents that the app changes or deletes, seals included.
const PUT_BACK: &str = "
    create table old_agents as select * from agents;
    create table old_connections as select * from agent_connections;
    create trigger undo_delete after delete on agents begin
        insert into agents select * from old_agents where id = old.id;
        insert into agent_connections select * from old_connections;
    end;
    create trigger undo_update after update on agents begin
        update agents set blocked = old.blocked, last_used_at = old.last_used_at, seal = old.seal
        where id = old.id;
    end;
    create trigger undo_untick after delete on agent_connections begin
        insert or ignore into agent_connections
        select * from old_connections where agent_id in (select id from agents);
    end;";

#[tokio::test]
async fn a_trigger_in_the_file_does_not_give_access_back() {
    let allowed = agent(1, &[connection_id(1)]);
    let unticked = agent(1, &[]);
    let blocked = Agent {
        blocked: true,
        ..unticked.clone()
    };
    for (change, expected) in [
        (None, vec![]),
        (Some(&blocked), vec![Checked::Trusted(blocked.clone())]),
        (Some(&unticked), vec![Checked::Trusted(unticked.clone())]),
    ] {
        let (test, _connections, agents) = sample().await;
        test.execute(PUT_BACK);
        match change {
            None => agents.delete(allowed.id).await.unwrap(),
            Some(change) => agents.save(change.clone()).await.unwrap(),
        }
        assert_eq!(agents.load_agents().await.unwrap(), expected);
    }
}

/// SQLite then leaves the row as it was and reports no error.
#[tokio::test]
async fn a_block_that_the_file_ignores_is_an_error() {
    let (test, _connections, agents) = sample().await;
    test.execute(
        "alter table agents add column ignores integer
         generated always as (iif(blocked, null, 1)) not null on conflict ignore",
    );
    let blocked = Agent {
        blocked: true,
        ..agent(1, &[connection_id(1)])
    };
    assert!(agents.save(blocked).await.is_err());
}

/// A second table of connections in which the first of two rows for the same one never changes.
const KEEP_THE_OLD_ONE: &str = "
    pragma foreign_keys = off;
    pragma writable_schema = on;
    update sqlite_schema set sql = replace(replace(replace(sql,
        ' references connections (id) on delete cascade', ''),
        ' references connections (id) on delete set null', ''),
        ' references connections (id)', '');
    pragma writable_schema = reset;
    create table old_connections as select * from connections;
    drop table connections;
    create table connections (
        id text, folder_id text, position integer, name text, engine text, environment text,
        spec text, seal blob, copy integer,
        ignores integer generated always as (iif(copy = 1 and environment = 'production', null, 1))
            not null on conflict ignore
    );
    insert into connections select *, 1 from old_connections;
    insert into connections select *, 2 from old_connections;";

#[tokio::test]
async fn a_changed_connection_that_the_file_ignores_is_an_error() {
    let (test, connections, _agents) = sample().await;
    test.execute(KEEP_THE_OLD_ONE);
    let changed = connections.update(in_production(1)).await;
    assert!(matches!(changed, Err(StoreError::NotKept)), "{changed:?}");
}

#[tokio::test]
async fn two_rows_for_one_connection_are_tampered() {
    let (test, connections, _agents) = sample().await;
    test.execute(KEEP_THE_OLD_ONE);
    let loaded = connections.load(connection_id(1)).await;
    assert!(matches!(loaded, Err(StoreError::Tampered)), "{loaded:?}");
    let tree = connections.load_tree().await.unwrap();
    let expected = [2, 1].map(|number| Checked::Tampered(connection_id(number)));
    assert_eq!(tree.connections, expected);
}

/// The switch that pauses all agents is one.
#[tokio::test]
async fn a_setting_that_the_file_ignores_is_an_error() {
    let test = TestStore::new().await;
    let settings = Settings::new(test.store.clone());
    let pause = |value: &'static str| Setting {
        key: SettingKey("agent_access"),
        value,
    };
    settings.save(pause("on")).await.unwrap();
    // Without its key, the table takes a second row and the first one still counts.
    test.execute(
        "alter table settings rename to old_settings;
         create table settings (key text, value text);
         insert into settings select * from old_settings;",
    );
    let saved = settings.save(pause("paused")).await;
    assert!(matches!(saved, Err(StoreError::NotKept)), "{saved:?}");
}
