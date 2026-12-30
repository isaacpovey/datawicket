use std::{ops::Range, sync::Arc};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, SignIn},
    engine::{
        ConnectRequest, Engine, EngineDescriptor, EngineError, ParsedUrl, Session, SpecError,
    },
};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use secrecy::ExposeSecret;

use super::{
    World,
    fake_database::{FakeDatabase, FakeSession},
};

/// Everything a real engine knows without a server, in front of the fake database.
struct Pretend<E> {
    engine: E,
    database: Arc<FakeDatabase>,
}

impl World {
    /// Reads the URLs of both databases, and signs in with the passwords it is given.
    pub fn with_urls(saved: Vec<Connection>) -> Self {
        let database = Arc::new(FakeDatabase::default());
        let engines: Vec<Arc<dyn Engine>> = vec![
            Arc::new(Pretend {
                engine: PostgresEngine::default(),
                database: Arc::clone(&database),
            }),
            Arc::new(Pretend {
                engine: MongoEngine::default(),
                database: Arc::clone(&database),
            }),
        ];
        Self::with_engines(saved, (database, engines))
    }
}

#[async_trait]
impl<E: Engine> Engine for Pretend<E> {
    fn descriptor(&self) -> &EngineDescriptor {
        self.engine.descriptor()
    }

    fn parse_url(&self, url: &str) -> Result<ParsedUrl, SpecError> {
        self.engine.parse_url(url)
    }

    fn validate(&self, connection: &Connection) -> Result<(), SpecError> {
        self.engine.validate(connection)
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        self.engine.statements(source)
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        self.database.while_slow().await;
        if matches!(request.connection.sign_in, SignIn::Password) {
            let password = request.credentials.password().await?;
            let seen = password.expose_secret().to_owned();
            self.database.passwords.lock().unwrap().push(seen);
        }
        FakeSession::open(&self.database).await
    }
}
