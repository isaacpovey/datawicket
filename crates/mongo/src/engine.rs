use std::{iter, ops::Range, sync::Arc};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, EngineId, RouteKind, SignInKind},
    engine::{
        ConnectRequest, DatabaseChoice, Engine, EngineDescriptor, EngineError, IamRegion, Language,
        ParsedUrl, Returns, SchemaChoice, Session, SpecError,
    },
};

use crate::{
    session::{DEFAULT_DATABASE, MongoSession},
    settings::settings,
    url,
};

pub struct MongoEngine {
    descriptor: EngineDescriptor,
}

impl Default for MongoEngine {
    fn default() -> Self {
        Self {
            descriptor: EngineDescriptor {
                id: EngineId("mongo".to_owned()),
                name: "MongoDB",
                logo: "mongo",
                routing: datawicket_core::engine::Routing::ReadPreference,
                language: Language::JavaScript,
                url_schemes: url::SCHEMES,
                default_port: url::DEFAULT_PORT,
                sign_ins: &[SignInKind::None, SignInKind::Password, SignInKind::AwsIam],
                routes: &[RouteKind::Direct, RouteKind::Ssh],
                iam_region: IamRegion::Unused,
                returns: Returns::Documents,
                databases: DatabaseChoice::OnePerRun {
                    default: DEFAULT_DATABASE,
                },
                schemas: SchemaChoice::None,
            },
        }
    }
}

#[async_trait]
impl Engine for MongoEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, url: &str) -> Result<ParsedUrl, SpecError> {
        url::parse(url)
    }

    fn validate(&self, connection: &Connection) -> Result<(), SpecError> {
        settings(connection).map(drop)
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        iter::once(0..source.len()).collect()
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(MongoSession::open(request).await?))
    }
}
