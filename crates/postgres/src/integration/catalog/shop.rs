use std::sync::Arc;

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    engine::{ConnectRequest, Engine, Session},
};
use tokio_postgres::{Client, NoTls};

use crate::{
    PostgresEngine,
    integration::{
        console::{FixedPassword, plain},
        server::{PASSWORD, Server, USER},
    },
};

const SEED: &str = include_str!("../../../../../docker/seed/shop.sql");
const FIXTURE: &str = include_str!("fixture.sql");

/// Takes its time and is still a read.
pub const NAP: &str =
    "create function nap(seconds float8) returns boolean language plpgsql stable as
    $$ begin perform pg_catalog.pg_sleep(seconds); return true; end $$";

/// The `shop` seed with the objects of `fixture.sql` beside it.
pub struct Shop {
    pub server: Server,
    pub admin: Client,
    pub session: Arc<dyn Session>,
}

impl Shop {
    pub async fn seed(server: Server) -> Self {
        let shop = Self::empty(server).await;
        let (_, seed) = SEED.split_once('\n').unwrap();
        let (tables, _) = seed.split_once("vacuum analyze;").unwrap();
        shop.admin.batch_execute(tables).await.unwrap();
        shop.admin.batch_execute(FIXTURE).await.unwrap();
        shop
    }

    pub async fn empty(server: Server) -> Self {
        let admin = client(&server, USER).await;
        let session = open(plain(&server)).await;
        Self {
            server,
            admin,
            session,
        }
    }

    pub async fn sign_in(&self, user: &str) -> Arc<dyn Session> {
        let mut request = plain(&self.server);
        request.connection.target.user = Some(user.to_owned());
        request.credentials = FixedPassword::new(PASSWORD);
        open(request).await
    }

    pub async fn open_database(&self, name: &str) -> (Client, Arc<dyn Session>) {
        let mut request = plain(&self.server);
        request.connection.target.database = Some(name.to_owned());
        (client(&self.server, name).await, open(request).await)
    }
}

pub async fn open(request: ConnectRequest) -> Arc<dyn Session> {
    PostgresEngine::default().connect(request).await.unwrap()
}

pub async fn client(server: &Server, database: &str) -> Client {
    let mut config = tokio_postgres::Config::new();
    config
        .host(server.address().ip().to_string())
        .port(server.port)
        .user(USER)
        .password(PASSWORD)
        .dbname(database);
    let (client, connection) = config.connect(NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

pub fn object(kind: ObjectKind, schema: &str, name: &str) -> ObjectRef {
    ObjectRef {
        kind,
        path: [USER, schema, name].map(str::to_owned).into(),
    }
}

pub fn table(schema: &str, name: &str) -> ObjectRef {
    object(ObjectKind::Table, schema, name)
}
