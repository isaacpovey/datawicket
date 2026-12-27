use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use datawicket_core::{
    agent::AgentIdentity,
    connection::{
        AgentId, Connection, ConnectionId, EngineId, Environment, Folder, FolderId, HostPort,
        Route, SignIn, Target, Tls,
    },
    seal::{Seal, Sealer},
};
use datawicket_store::{Agent, OpenStore, Store, StoreError};
use tempfile::TempDir;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

pub const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

/// Exposes the content in the seal, so any change to it is caught and nothing needs hashing.
struct FixedKeySealer;

impl Sealer for FixedKeySealer {
    fn seal(&self, content: &[u8]) -> Seal {
        Seal([b"test key ", content].concat())
    }

    fn verify(&self, content: &[u8], seal: &Seal) -> bool {
        self.seal(content) == *seal
    }
}

pub struct TestStore {
    pub store: Store,
    pub path: PathBuf,
    _directory: TempDir,
}

impl TestStore {
    pub async fn new() -> Self {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("datawicket.db");
        Self {
            store: open(&path).await.unwrap(),
            path,
            _directory: directory,
        }
    }

    /// Plain SQL from outside the app.
    pub fn execute(&self, sql: &str) {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    /// Where it starts in the file.
    pub fn first_page_of(&self, table: &str) -> usize {
        let place = "select (rootpage - 1) * page_size from sqlite_schema, pragma_page_size
             where name = ?1";
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .query_row(place, [table], |row| row.get::<_, i64>(0))
            .unwrap()
            .try_into()
            .unwrap()
    }

    /// Adds a copy of each row, which the table does not take, and leaves it defined as before.
    /// Its index knows only the first rows, unless `indexing` gives `kept` another one.
    pub fn copy_rows(&self, (table, indexing): (&str, &str)) {
        self.execute(&format!(
            "pragma foreign_keys = off;
             create table kept as select * from sqlite_schema where tbl_name = '{table}';
             pragma writable_schema = on;
             delete from sqlite_schema where tbl_name = '{table}' and type = 'index';
             update sqlite_schema set sql = replace(sql, ' primary key', '') where name = '{table}';
             pragma writable_schema = reset;
             insert into {table} select * from {table};
             {indexing}
             pragma writable_schema = on;
             delete from sqlite_schema where tbl_name = '{table}';
             insert into sqlite_schema select * from kept;
             pragma writable_schema = reset;
             drop table kept;"
        ));
    }
}

pub async fn open(path: &Path) -> Result<Store, StoreError> {
    Store::open(OpenStore {
        path: path.to_path_buf(),
        sealer: Arc::new(FixedKeySealer),
    })
    .await
}

pub fn connection_id(number: u128) -> ConnectionId {
    ConnectionId(Uuid::from_u128(number))
}

pub fn folder_id(number: u128) -> FolderId {
    FolderId(Uuid::from_u128(number))
}

pub fn agent_id(number: u128) -> AgentId {
    AgentId(Uuid::from_u128(number))
}

pub fn connection(number: u128) -> Connection {
    Connection {
        id: connection_id(number),
        folder: None,
        position: 0,
        name: format!("shop-{number}"),
        engine: EngineId("postgres".into()),
        environment: Environment::Staging,
        read_only: false,
        target: Target {
            hosts: vec![HostPort {
                host: "db.example.com".into(),
                port: 5432,
            }],
            reader: None,
            discover_hosts: false,
            user: Some("reader".into()),
            database: Some("shop".into()),
            options: vec![("search_path".into(), "public".into())],
        },
        sign_in: SignIn::AwsIam {
            profile: "shop".into(),
            region: Some("eu-west-1".into()),
        },
        route: Route::Direct,
        tls: Tls::Verified {
            root_certificate: None,
        },
    }
}

pub fn folder(number: u128) -> Folder {
    Folder {
        id: folder_id(number),
        parent: None,
        name: format!("folder-{number}"),
        position: 0,
    }
}

pub fn agent(number: u128, connections: &[ConnectionId]) -> Agent {
    Agent {
        id: agent_id(number),
        name: "Claude Code".into(),
        identity: AgentIdentity::Verified {
            team: "TEAM123456".into(),
            identifier: "com.example.agent".into(),
        },
        signer: Some("Example Ltd".into()),
        created_at: NOW,
        last_used_at: NOW + Duration::nanoseconds(1),
        blocked: false,
        connections: connections.iter().copied().collect(),
    }
}
