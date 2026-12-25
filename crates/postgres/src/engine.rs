use std::{ops::Range, sync::Arc};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, EngineId, Route, RouteKind, SignIn, SignInKind, Tls},
    engine::{
        ConnectRequest, DatabaseChoice, Engine, EngineDescriptor, EngineError, IamRegion, Language,
        ParsedUrl, Returns, Session, SpecError,
    },
};

use crate::{
    connection::{Connector, endpoint},
    session::PostgresSession,
    statements::statements,
    url,
};

pub struct PostgresEngine {
    descriptor: EngineDescriptor,
}

impl Default for PostgresEngine {
    fn default() -> Self {
        Self {
            descriptor: EngineDescriptor {
                id: EngineId("postgres".to_owned()),
                name: "Postgres",
                logo: "postgres",
                language: Language::Sql,
                url_schemes: url::SCHEMES,
                default_port: url::DEFAULT_PORT,
                sign_ins: &[SignInKind::None, SignInKind::Password, SignInKind::AwsIam],
                routes: &[RouteKind::Direct, RouteKind::Ssh, RouteKind::AwsSsm],
                iam_region: IamRegion::Used,
                returns: Returns::Rows,
                databases: DatabaseChoice::OnePerConnection,
            },
        }
    }
}

#[async_trait]
impl Engine for PostgresEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, url: &str) -> Result<ParsedUrl, SpecError> {
        url::parse(url)
    }

    fn validate(&self, connection: &Connection) -> Result<(), SpecError> {
        endpoint(&connection.target)?;
        match connection.sign_in {
            SignIn::None | SignIn::Password => Ok(()),
            SignIn::AwsIam { .. } => match (&connection.route, &connection.tls) {
                (Route::Ssh { .. }, _) => Err(SpecError::Route(RouteKind::Ssh)),
                (Route::Direct | Route::AwsSsm { .. }, Tls::Off | Tls::Unverified) => {
                    Err(SpecError::NeedsVerifiedTls)
                }
                (Route::Direct | Route::AwsSsm { .. }, Tls::Verified { .. }) => Ok(()),
            },
        }
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        statements(source)
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        // A saved connection may have been edited outside the app, and an RDS token must
        // never go to a server nobody checked.
        self.validate(&request.connection)
            .map_err(|error| EngineError::Unsupported(error.to_string()))?;
        let connector = Connector::new(request).await?;
        let session = PostgresSession::open(connector).await?;
        Ok(Arc::new(session))
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::{
        connection::{ConnectionId, Environment, HostPort, Target},
        engine::{AwsKeys, Credentials},
    };
    use secrecy::SecretString;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    struct NoCredentials;

    #[async_trait]
    impl Credentials for NoCredentials {
        async fn password(&self) -> Result<SecretString, EngineError> {
            Err(EngineError::Unsupported("a password".to_owned()))
        }

        async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
            Err(EngineError::Unsupported("AWS keys".to_owned()))
        }
    }

    /// The first message to a server that gives this answer to it, and what comes of that.
    async fn connect(options: &[(&str, &str)], answer: &[u8]) -> (Vec<u8>, EngineError) {
        let mut connection = connection(SignIn::None, Route::Direct, Tls::Off);
        connection.target.options = options
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let request = ConnectRequest {
            connection,
            dial: Some(server.local_addr().unwrap()),
            credentials: Arc::new(NoCredentials),
            application_name: "DataWicket tests".to_owned(),
        };
        let first_message = async {
            let (mut socket, _) = server.accept().await.unwrap();
            let length = usize::try_from(socket.read_u32().await.unwrap()).unwrap();
            let mut message = vec![0; length - size_of::<u32>()];
            socket.read_exact(&mut message).await.unwrap();
            socket.write_all(answer).await.unwrap();
            message
        };
        let engine = PostgresEngine::default();
        let (session, message) = tokio::join!(engine.connect(request), first_message);
        (message, session.err().unwrap())
    }

    /// The `options` in the first message to the server, which hangs up after it.
    async fn sent_options(options: &[(&str, &str)]) -> Option<String> {
        let (message, _) = connect(options, &[]).await;
        let protocol_version = size_of::<u32>();
        let text = String::from_utf8(message[protocol_version..].to_vec()).unwrap();
        let mut parts = text.split('\0');
        parts.find(|part| *part == "options")?;
        parts.next().map(str::to_owned)
    }

    fn connection(sign_in: SignIn, route: Route, tls: Tls) -> Connection {
        Connection {
            id: ConnectionId::generate(),
            folder: None,
            position: 0,
            name: "shop".to_owned(),
            engine: EngineId("postgres".to_owned()),
            environment: Environment::Production,
            target: Target {
                hosts: vec![HostPort {
                    host: "db.shop.example".to_owned(),
                    port: 5432,
                }],
                discover_hosts: false,
                user: Some("shop".to_owned()),
                database: Some("shop".to_owned()),
                options: vec![],
            },
            sign_in,
            route,
            tls,
        }
    }

    fn iam() -> SignIn {
        SignIn::AwsIam {
            profile: "shop".to_owned(),
            region: None,
        }
    }

    fn ssh() -> Route {
        Route::Ssh {
            host: "bastion.shop.example".to_owned(),
            port: 22,
            user: "shop".to_owned(),
            key: None,
        }
    }

    fn ssm() -> Route {
        Route::AwsSsm {
            instance: "i-0123456789abcdef0".to_owned(),
            profile: "shop".to_owned(),
            region: "eu-west-1".to_owned(),
        }
    }

    fn verified() -> Tls {
        Tls::Verified {
            root_certificate: None,
        }
    }

    #[test]
    fn iam_needs_verified_tls_and_no_ssh() {
        let engine = PostgresEngine::default();
        for (sign_in, route, tls, expected) in [
            (SignIn::Password, Route::Direct, Tls::Off, Ok(())),
            (SignIn::Password, ssh(), Tls::Unverified, Ok(())),
            (SignIn::Password, ssm(), verified(), Ok(())),
            (iam(), Route::Direct, verified(), Ok(())),
            (iam(), ssm(), verified(), Ok(())),
            (
                iam(),
                Route::Direct,
                Tls::Off,
                Err(SpecError::NeedsVerifiedTls),
            ),
            (
                iam(),
                ssm(),
                Tls::Unverified,
                Err(SpecError::NeedsVerifiedTls),
            ),
            (
                iam(),
                ssh(),
                verified(),
                Err(SpecError::Route(RouteKind::Ssh)),
            ),
        ] {
            assert_eq!(engine.validate(&connection(sign_in, route, tls)), expected);
        }
    }

    #[test]
    fn a_target_is_one_host_with_a_port() {
        let host = |host: &str, port| HostPort {
            host: host.to_owned(),
            port,
        };
        for hosts in [
            vec![],
            vec![host("", 5432)],
            vec![host("db.shop.example", 0)],
            vec![host("/var/run/postgresql", 5432)],
            vec![host("one.example", 5432), host("two.example", 5432)],
        ] {
            let mut connection = connection(SignIn::Password, ssm(), verified());
            connection.target.hosts = hosts;
            assert_eq!(
                PostgresEngine::default().validate(&connection),
                Err(SpecError::UnknownUrl)
            );
        }
    }

    /// RDS Proxy refuses a connection that sends them, even empty.
    #[tokio::test]
    async fn sends_options_only_when_there_are_some() {
        for (options, expected) in [
            (&[][..], None),
            (&[("connect_timeout", "5")], None),
            (&[("options", ""), ("options", "")], None),
            (
                &[("options", "-c work_mem=8MB"), ("search_path", "a, b")],
                Some("-c work_mem=8MB -c search_path=a,\\ b"),
            ),
        ] {
            assert_eq!(
                sent_options(options).await.as_deref(),
                expected,
                "{options:?}"
            );
        }
    }

    fn refusal(code: &str) -> Vec<u8> {
        let fields = format!("SFATAL\0VFATAL\0C{code}\0Mno\0\0");
        let length = u32::try_from(size_of::<u32>() + fields.len()).unwrap();
        [b"E", &length.to_be_bytes()[..], fields.as_bytes()].concat()
    }

    #[tokio::test]
    async fn only_a_server_that_does_not_support_options_is_said_to_refuse_them() {
        let search_path = &[("search_path", "sales")][..];
        for (options, code, blames_options) in [
            (search_path, "0A000", true),
            (&[("options", "-c jit=off")], "0A000", true),
            (&[], "0A000", false),
            (search_path, "3D000", false),
        ] {
            let (_, error) = connect(options, &refusal(code)).await;
            match blames_options {
                true => assert!(matches!(error, EngineError::Unsupported(_)), "{error:?}"),
                false => assert!(
                    matches!(&error, EngineError::Query { code: Some(it), .. } if it == code),
                    "{error:?}"
                ),
            }
        }
    }
}
