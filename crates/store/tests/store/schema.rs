//! Someone who can write the file can change its tables too, and needs no key for that.

use std::fs;

use datawicket_access::{Effect, Levels};
use datawicket_core::{
    connection::{Connection, Environment},
    operation::Risk,
};
use datawicket_store::{
    AccessLevels, Agent, Agents, Catalogs, Checked, Connections, NewGrant, Setting, SettingKey,
    Settings, StoreError,
};
use time::Duration;

use crate::{
    records::catalog,
    support::{NOW, TestStore, agent, agent_id, connection, connection_id, open},
};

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
    test.copy_rows(("access_levels", ""));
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
}

#[tokio::test]
async fn two_sealed_rows_for_one_thing_are_not_trusted() {
    let (test, connections, agents) = sample().await;
    for table in ["connections", "access_levels", "agents"] {
        test.copy_rows((table, ""));
    }
    assert_eq!(
        connections.load_tree().await.unwrap().connections,
        [Checked::Tampered(connection_id(1))]
    );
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
        test.copy_rows(("agents", ""));
        let changed = match change {
            None => agents.delete(agent_id(1)).await,
            Some(agent) => agents.save(agent).await,
        };
        assert!(matches!(changed, Err(StoreError::NotKept)), "{changed:?}");
        let left = agents.load_agents().await.unwrap();
        assert_eq!(left, [Checked::Tampered(agent_id(1))]);
    }
}

#[tokio::test]
async fn a_changed_connection_that_leaves_the_old_one_behind_is_not_saved() {
    let (test, connections, _agents) = sample().await;
    test.copy_rows(("connections", ""));
    let production = Connection {
        environment: Environment::Production,
        ..connection(1)
    };
    let changed = connections.update(production).await;
    assert!(matches!(changed, Err(StoreError::NotKept)), "{changed:?}");
}

const AGENT_ACCESS: SettingKey = SettingKey("agent_access");

fn agent_access(value: &'static str) -> Setting<&'static str> {
    Setting {
        key: AGENT_ACCESS,
        value,
    }
}

/// The switch that pauses all agents is a setting too.
#[tokio::test]
async fn a_setting_that_leaves_the_old_one_behind_is_not_saved() {
    let (test, _connections, _agents) = sample().await;
    let settings = Settings::new(test.store.clone());
    settings.save(agent_access("on")).await.unwrap();
    let knows_both = "create index both on settings (key);
        update kept set rootpage = (select rootpage from sqlite_schema where name = 'both')
        where type = 'index';";
    test.copy_rows(("settings", knows_both));
    let saved = settings.save(agent_access("paused")).await;
    assert!(matches!(saved, Err(StoreError::NotKept)), "{saved:?}");
}

/// Each lets SQLite undo later what the app changed, after it was read back.
const UNDONE_LATER: &[(&str, &str)] = &[
    (
        "a later setting takes the place of the pause",
        "drop table settings;
         create table settings (key text primary key, value text not null,
             slot integer generated always as (1) unique);",
    ),
    (
        "the same with an index on the table as it was",
        "create unique index one_place on SETTINGS (length(key) > 0);",
    ),
    (
        "the same with an index that says in another type which table it is on",
        "create unique index one_place on settings (length(key) > 0);
         pragma writable_schema = on;
         update sqlite_schema set tbl_name = cast(tbl_name as blob) where name = 'one_place';
         pragma writable_schema = off;
         pragma schema_version = 1000;",
    ),
    (
        "the same with an index on a name that SQLite reads only the start of",
        "create unique index one_place on settings (length(key) > 0);
         pragma writable_schema = on;
         update sqlite_schema set tbl_name = tbl_name || char(0) || 'x' where name = 'one_place';
         pragma writable_schema = off;
         pragma schema_version = 1000;",
    ),
    (
        "the settings show what a view says",
        "alter table settings rename to kept;
         create view lies as select rowid as id, key, iif(changes() = 1, value, 'on') as value
             from kept;
         create virtual table settings using fts5(key, value, content='lies', content_rowid='id');",
    ),
    (
        "temporary access stays when all of it is deleted",
        "alter table temporary_grants rename to kept;
         create virtual table temporary_grants using fts5(
             agent_id, connection_id, up_to, until, seal, content='kept', content_rowid='rowid');",
    ),
    (
        "levels go back when temporary access is deleted",
        "alter table access_levels rename to kept;
         create table access_levels (
             connection_id text primary key, read text, change text, high text, seal blob,
             grant_id integer references temporary_grants (rowid) on delete set default);
         insert into access_levels select *, null from kept;",
    ),
    (
        "a deleted connection stays",
        "create table kept as select * from connections;
         drop table connections;
         create virtual table connections using fts5(
             id, folder_id, position, name, engine, environment, spec, seal,
             content='kept', content_rowid='rowid');",
    ),
];

#[tokio::test]
async fn tables_that_can_undo_a_change_are_refused() {
    for (what, sql) in UNDONE_LATER {
        let (test, connections, _agents) = sample().await;
        test.execute(&format!("pragma foreign_keys = off; {sql}"));
        let read = connections.load_levels().await;
        assert!(
            matches!(read, Err(StoreError::TablesChanged)),
            "{what}: {read:?}"
        );
        let settings = Settings::new(test.store.clone());
        let written = settings.save(agent_access("paused")).await;
        assert!(
            matches!(written, Err(StoreError::TablesChanged)),
            "{what}: {written:?}"
        );
        let opened = open(&test.path).await.err();
        assert!(
            matches!(opened, Some(StoreError::TablesChanged)),
            "{what}: {opened:?}"
        );
    }
}

#[tokio::test]
async fn each_table_that_gives_access_is_compared() {
    for table in [
        "connections",
        "access_levels",
        "agents",
        "agent_connections",
        "temporary_grants",
        "settings",
    ] {
        let (test, connections, _agents) = sample().await;
        test.execute(&format!("alter table {table} add column more text"));
        let read = connections.load_levels().await;
        assert!(
            matches!(read, Err(StoreError::TablesChanged)),
            "{table}: {read:?}"
        );
    }
}

/// A new catalog then writes a row to the settings.
const SHARED_PAGES: &str = r#"
    pragma writable_schema = on;
    update sqlite_schema set
        sql = 'CREATE TABLE catalogs (
            key text default ''agent_access'' primary key on conflict replace,
            value text default ''"on"'',
            connection_id text, objects text, fetched_at integer)',
        rootpage = (select rootpage from sqlite_schema where name = 'settings')
    where name = 'catalogs';
    update sqlite_schema set rootpage =
        (select rootpage from sqlite_schema where name = 'sqlite_autoindex_settings_1')
    where name = 'sqlite_autoindex_catalogs_1';
    pragma writable_schema = off;
    pragma schema_version = 1000;"#;

#[tokio::test]
async fn a_table_that_shares_the_pages_of_the_settings_is_refused() {
    let in_another_type = SHARED_PAGES.replace("select rootpage", "select cast(rootpage as blob)");
    for shared in [SHARED_PAGES, &in_another_type] {
        let (test, _connections, _agents) = sample().await;
        let settings = Settings::new(test.store.clone());
        settings.save(agent_access("paused")).await.unwrap();
        test.execute(shared);
        let catalogs = Catalogs::new(test.store.clone());
        let saved = catalogs.save(catalog(1, "orders")).await;
        assert!(matches!(saved, Err(StoreError::TablesChanged)), "{saved:?}");
    }
}

/// With its rows in the wrong order, SQLite finds none of them again to delete it.
#[tokio::test]
async fn temporary_access_that_outlives_the_app_is_refused() {
    let (test, _connections, agents) = sample().await;
    let hour = NewGrant {
        agent: agent_id(1),
        connection: connection(1),
        up_to: Risk::Change,
        until: NOW + Duration::HOUR,
    };
    agents.save_temporary_grant(hour).await.unwrap();
    test.execute(
        "pragma foreign_keys = off;
         insert into temporary_grants values ('x', 'y', 'change', 0, x'00');
         pragma wal_checkpoint(truncate);",
    );
    let copy = test.path.with_file_name("copy.db");
    let mut file = fs::read(&test.path).unwrap();
    let page = test.first_page_of("temporary_grants");
    let row_offsets = page + 8..page + 12;
    file[row_offsets].rotate_left(2);
    fs::write(&copy, file).unwrap();
    let opened = open(&copy).await.err();
    assert!(matches!(opened, Some(StoreError::NotKept)), "{opened:?}");
}

/// SQLite reads the tables again only when a number in the file changes.
#[tokio::test]
async fn tables_that_look_right_again_are_read_again() {
    let (test, _connections, _agents) = sample().await;
    let settings = Settings::new(test.store.clone());
    settings.save(agent_access("on")).await.unwrap();
    let change = |from: &str, to: &str| {
        let (from, to) = (from.replace('\'', "''"), to.replace('\'', "''"));
        test.execute(&format!(
            "pragma writable_schema = on;
             update sqlite_schema set sql = replace(sql, '{from}', '{to}') where name = 'settings';
             pragma writable_schema = off;
             pragma schema_version = 1000;"
        ));
    };
    let (kept, ignored) = (
        "value text not null",
        "value text not null, ignores integer as (iif(value = '\"paused\"', null, 1))
             not null on conflict ignore",
    );
    change(kept, ignored);
    let changed = settings.load::<String>(AGENT_ACCESS).await;
    assert!(
        matches!(changed, Err(StoreError::TablesChanged)),
        "{changed:?}"
    );
    change(ignored, kept);
    settings.save(agent_access("paused")).await.unwrap();
}

#[tokio::test]
async fn tables_that_give_no_access_are_not_compared() {
    let (test, connections, _agents) = sample().await;
    test.execute(
        "alter table tabs add column note text;
         create index by_name on saved_queries (name);
         create view shops as select * from connections;",
    );
    connections.load_levels().await.unwrap();
    open(&test.path).await.unwrap();
}

#[tokio::test]
async fn a_paired_reader_must_be_present_trusted_and_unique() {
    use datawicket_core::connection::{Reader, ReaderSource};

    let (test, connections, _agents) = sample().await;
    let mut writer = connection(1);
    let reader = connection(2);
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader.id),
        fallback: false,
    });
    connections.update(writer.clone()).await.unwrap();
    assert!(matches!(
        connections.load_pair(writer.id).await,
        Err(StoreError::NotFound)
    ));
    connections.create(reader.clone()).await.unwrap();
    test.execute("update connections set seal = x'' where name = 'shop-2'");
    assert!(matches!(
        connections.load_pair(writer.id).await,
        Err(StoreError::Tampered)
    ));
    connections.update(reader).await.unwrap();
    test.copy_rows((
        "connections",
        "delete from connections where name = 'shop-1' and rowid > 2;",
    ));
    assert!(connections.load(writer.id).await.is_ok());
    assert!(matches!(
        connections.load_pair(writer.id).await,
        Err(StoreError::Tampered)
    ));
}
