use std::{ops::Range, sync::Arc};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, EngineId, RouteKind, SignIn, SignInKind},
    engine::{
        ConnectRequest, DatabaseChoice, Engine, EngineDescriptor, EngineError, IamRegion, Language,
        ParsedUrl, Returns, Routing, SchemaChoice, Session, SpecError,
    },
};

use crate::{
    connection::{Connector, endpoint},
    session::SqlServerSession,
    sql::places,
    url,
};

pub struct SqlServerEngine {
    descriptor: EngineDescriptor,
}

impl Default for SqlServerEngine {
    fn default() -> Self {
        Self {
            descriptor: EngineDescriptor {
                id: EngineId("sqlserver".to_owned()),
                name: "SQL Server",
                logo: "sqlserver",
                language: Language::Sql,
                url_schemes: url::SCHEMES,
                default_port: url::DEFAULT_PORT,
                sign_ins: &[SignInKind::Password],
                routes: &[RouteKind::Direct, RouteKind::Ssh, RouteKind::AwsSsm],
                iam_region: IamRegion::Unused,
                returns: Returns::Rows,
                databases: DatabaseChoice::OnePerConnection,
                schemas: SchemaChoice::None,
                routing: Routing::None,
            },
        }
    }
}

#[async_trait]
impl Engine for SqlServerEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, url: &str) -> Result<ParsedUrl, SpecError> {
        url::parse(url)
    }

    fn validate(&self, connection: &Connection) -> Result<(), SpecError> {
        endpoint(&connection.target)?;
        match (&connection.sign_in, &connection.target.user) {
            (SignIn::Password, Some(user)) if !user.is_empty() => Ok(()),
            (SignIn::Password, _) => Err(SpecError::MissingUser),
            (SignIn::None, _) => Err(SpecError::SignIn(SignInKind::None)),
            (SignIn::AwsIam { .. }, _) => Err(SpecError::SignIn(SignInKind::AwsIam)),
        }
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        places(source)
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        // A saved connection may have been edited outside the app.
        let unsupported = |error: SpecError| EngineError::Unsupported(error.to_string());
        self.validate(&request.connection).map_err(unsupported)?;
        let connector = Connector::new(request).map_err(unsupported)?;
        Ok(Arc::new(SqlServerSession::open(connector).await?))
    }
}
