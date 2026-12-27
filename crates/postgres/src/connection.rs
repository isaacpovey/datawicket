use std::{
    future::poll_fn,
    net::SocketAddr,
    pin::{Pin, pin},
    sync::Arc,
    time::Duration,
};

use datawicket_core::{
    connection::{HostPort, ServerConnectionId, SignIn, Target, Tls},
    engine::{ConnectRequest, Credentials, EngineError, ServerInfo, SpecError},
};
use secrecy::ExposeSecret;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::lookup_host,
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_postgres::{
    AsyncMessage, Client, Config, Socket, config::SslMode, error::SqlState, tls::MakeTlsConnect,
    types::Type,
};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{
    cancel::Canceller,
    error::{PostgresError, while_connecting, while_starting_up},
    tls::client_config,
};

/// Covers the network, TLS and signing in.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The run's outbox counts bytes, and a notice may be large, so they wait there and not here.
const NOTICE_BUFFER: usize = 1;

/// The text forms that `decode` reads. The user may change them with `set`, and
/// then sees the text they asked for.
const SESSION_SETTINGS: &str =
    "set datestyle to iso; set bytea_output to hex; set extra_float_digits to 1";

type SignedIn = (
    Client,
    tokio_postgres::Connection<Socket, <MakeRustlsConnect as MakeTlsConnect<Socket>>::Stream>,
);

/// Opens server connections, signing in afresh each time.
pub(crate) struct Connector {
    config: Config,
    tls: MakeRustlsConnect,
    /// The real name, because that is what TLS checks.
    host: String,
    /// Where the host is, or the tunnel to it.
    dial: (String, u16),
    sign_in: SignIn,
    credentials: Arc<dyn Credentials>,
}

pub(crate) struct Connection {
    pub client: Client,
    pub server: ServerInfo,
    pub link: Link,
}

/// What a run needs next to the client: the server's notices, and a way to interrupt it.
pub(crate) struct Link {
    pub id: ServerConnectionId,
    /// The tab may have settings or temporary objects that a reader cannot see.
    pub session_bound: bool,
    pub notices: mpsc::Receiver<String>,
    canceller: Canceller,
    /// `None` once the socket was dropped.
    driver: Option<JoinHandle<()>>,
}

impl Connector {
    pub(crate) async fn new(request: ConnectRequest) -> Result<Self, EngineError> {
        let endpoint = endpoint(&request.connection.target)
            .map_err(|error| EngineError::Unsupported(error.to_string()))?;
        let config = configure(&request, endpoint);
        let host = endpoint.host.clone();
        let dial = match request.dial {
            Some(dial) => (dial.ip().to_string(), dial.port()),
            None => (host.clone(), endpoint.port),
        };
        let tls = request.connection.tls;
        let tls = tokio::task::spawn_blocking(move || client_config(&tls))
            .await
            .map_err(|error| EngineError::Driver(error.to_string()))?
            .map_err(|error| EngineError::Driver(error.to_string()))?;
        Ok(Self {
            config,
            tls: MakeRustlsConnect::new(tls),
            host,
            dial,
            sign_in: request.connection.sign_in,
            credentials: request.credentials,
        })
    }

    pub(crate) async fn open(&self) -> Result<Connection, EngineError> {
        let mut config = self.config.clone();
        match self.sign_in {
            SignIn::None => {}
            SignIn::Password | SignIn::AwsIam { .. } => {
                config.password(self.credentials.password().await?.expose_secret());
            }
        }
        timeout(CONNECT_TIMEOUT, self.connect(&config))
            .await
            .or(Err(self.unreachable()))?
    }

    fn unreachable(&self) -> EngineError {
        EngineError::Unreachable {
            host: self.host.clone(),
        }
    }

    /// The connection looks for names without a schema only in this one, besides the server's own.
    pub(crate) async fn open_in(&self, schema: Option<&str>) -> Result<Connection, EngineError> {
        let mut connection = self.open().await?;
        if let Some(schema) = schema {
            timeout(CONNECT_TIMEOUT, connection.choose(schema))
                .await
                .or(Err(EngineError::Lost))?
                .map_err(|error| while_connecting(&error, &self.host))?
                .ok_or_else(|| no_schema(schema))?;
        }
        Ok(connection)
    }

    async fn connect(&self, config: &Config) -> Result<Connection, EngineError> {
        let (server_address, (client, connection)) = self.reach(config).await?;
        let server = server_info(&connection);
        let (sender, notices) = mpsc::channel(NOTICE_BUFFER);
        let mut link = Link {
            id: ServerConnectionId::generate(),
            session_bound: false,
            notices,
            canceller: Canceller {
                token: client.cancel_token(),
                tls: self.tls.clone(),
                host: self.host.clone(),
                server: server_address,
            },
            driver: Some(tokio::spawn(drive(connection, sender))),
        };
        link.discard_notices_during(pin!(client.batch_execute(SESSION_SETTINGS)))
            .await
            .map_err(|error| while_connecting(&error, &self.host))?;
        Ok(Connection {
            client,
            server,
            link,
        })
    }

    /// The driver would try them all by itself, but not tell which one a cancel has to go to.
    async fn reach(&self, config: &Config) -> Result<(SocketAddr, SignedIn), EngineError> {
        let addresses = lookup_host(&self.dial).await;
        let mut failure = self.unreachable();
        for address in addresses.or(Err(self.unreachable()))? {
            let mut config = config.clone();
            config.hostaddr(address.ip()).port(address.port());
            match config.connect(self.tls.clone()).await {
                Ok(signed_in) => return Ok((address, signed_in)),
                Err(error) => failure = while_starting_up(&error, (&self.host, &config)),
            }
        }
        Err(failure)
    }
}

fn no_schema(name: &str) -> EngineError {
    EngineError::Query {
        message: format!("schema {name:?} does not exist, or this user may not use it"),
        code: Some(SqlState::INVALID_SCHEMA_NAME.code().to_owned()),
        position: None,
    }
}

impl Connection {
    /// `None` when names are not looked for there, such as for `$user` or one that is gone.
    async fn choose(&mut self, schema: &str) -> Result<Option<()>, tokio_postgres::Error> {
        let choose =
            "select pg_catalog.set_config('search_path', pg_catalog.quote_ident($1), false)";
        let current = "select pg_catalog.current_schema()::pg_catalog.text";
        let client = &self.client;
        let choosing = pin!(async {
            client.query_typed(choose, &[(&schema, Type::TEXT)]).await?;
            client.query_typed_one(current, &[]).await?.try_get(0)
        });
        let chosen: Option<String> = self.link.discard_notices_during(choosing).await?;
        Ok((chosen.as_deref() == Some(schema)).then_some(()))
    }

    /// Says goodbye, so the server rolls back an open transaction before this returns.
    pub(crate) async fn close(self) {
        drop(self.client);
        // The driver waits for someone to take a notice, and nobody will.
        drop(self.link.notices);
        if let Some(driver) = self.link.driver {
            // It can only fail by panicking, and then the socket is closed too.
            driver.await.unwrap_or(());
        }
    }

    /// Stops what the server is doing first. Closing alone does not: the server looks at that
    /// only after the statement, which may be waiting for a lock while its transaction holds
    /// others. The cancel may also arrive late, so nothing else can run on this connection.
    pub(crate) async fn stop(self) {
        let driver = self.link.driver.as_ref().map(JoinHandle::abort_handle);
        let stopped = async {
            // Without the cancel, the statement runs until it ends by itself.
            drop(self.link.canceller.send().await);
            self.close().await;
        };
        if timeout(CONNECT_TIMEOUT, stopped).await.is_err()
            && let Some(driver) = driver
        {
            driver.abort();
        }
    }
}

impl Link {
    /// Awaiting the server without taking its notices would block both.
    pub(crate) async fn discard_notices_during<T>(
        &mut self,
        mut work: Pin<&mut impl Future<Output = T>>,
    ) -> T {
        loop {
            tokio::select! {
                outcome = &mut work => return outcome,
                Some(_) = self.notices.recv() => {}
            }
        }
    }

    pub(crate) async fn cancel_statement(&self) -> Result<(), PostgresError> {
        self.canceller.cancel().await
    }

    /// Drops the socket without waiting for the server.
    pub(crate) fn cut(&mut self) {
        if let Some(driver) = self.driver.take() {
            driver.abort();
        }
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.driver.is_none()
    }
}

/// Several hosts would need a tunnel and an RDS token for each, so there is exactly one.
/// A leading slash would mean a Unix socket.
pub(crate) fn endpoint(target: &Target) -> Result<&HostPort, SpecError> {
    match target.hosts.as_slice() {
        [endpoint]
            if endpoint.port != 0
                && !endpoint.host.is_empty()
                && !endpoint.host.starts_with('/') =>
        {
            Ok(endpoint)
        }
        _ => Err(SpecError::UnknownUrl),
    }
}

fn configure(request: &ConnectRequest, endpoint: &HostPort) -> Config {
    let target = &request.connection.target;
    let mut config = Config::new();
    config
        .host(&endpoint.host)
        .application_name(&request.application_name)
        .ssl_mode(match request.connection.tls {
            Tls::Off => SslMode::Disable,
            Tls::Unverified | Tls::Verified { .. } => SslMode::Require,
        });
    if let Some(user) = &target.user {
        config.user(user);
    }
    if let Some(database) = &target.database {
        config.dbname(database);
    }
    // RDS Proxy refuses a connection that sends this at all, even empty.
    if let Some(options) = startup_options(&target.options) {
        config.options(options);
    }
    config
}

fn startup_options(options: &[(String, String)]) -> Option<String> {
    let settings: Vec<_> = options
        .iter()
        .filter_map(|(name, value)| match name.as_str() {
            "options" => Some(value.clone()),
            "search_path" => Some(format!(
                "-c search_path={}",
                value.replace('\\', "\\\\").replace(' ', "\\ ")
            )),
            _ => None,
        })
        .filter(|setting| !setting.is_empty())
        .collect();
    (!settings.is_empty()).then(|| settings.join(" "))
}

fn server_info<S, T>(connection: &tokio_postgres::Connection<S, T>) -> ServerInfo
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    ServerInfo {
        version: connection
            .parameter("server_version")
            .unwrap_or("unknown")
            .to_owned(),
        signed_in_as: connection
            .parameter("session_authorization")
            .map(str::to_owned),
    }
}

async fn drive<S, T>(
    mut connection: tokio_postgres::Connection<S, T>,
    notices: mpsc::Sender<String>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(Ok(message)) = poll_fn(|context| connection.poll_message(context)).await {
        if let AsyncMessage::Notice(notice) = message {
            // The shared connection has nobody listening.
            notices
                .send(notice.message().to_owned())
                .await
                .unwrap_or(());
        }
    }
}
