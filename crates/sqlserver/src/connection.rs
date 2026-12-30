use std::{net::SocketAddr, num::NonZeroU64, sync::Arc, time::Duration};

use datawicket_core::{
    connection::{HostPort, ServerConnectionId, SignIn, Target, Tls},
    engine::{ConnectRequest, Credentials, EngineError, ServerInfo, SpecError},
    value::Value,
};
use mssql_tds::{
    connection::{
        client_context::ClientContext,
        tds_client::{ResultSet, StatementResult, TdsClient},
    },
    connection_provider::tds_connection_provider::TdsConnectionProvider,
    core::{EncryptionOptions, EncryptionSetting},
    datatypes::sqltypes::SqlType,
    error::Error,
    message::{
        login_options::ApplicationIntent,
        parameters::rpc_parameters::{RpcParameter, StatusFlags},
    },
};
use secrecy::ExposeSecret;
use tokio::time::timeout;

use crate::{
    decode::{column, decode},
    error::{SqlServerError, during_own_query, while_connecting},
    url::{is_strict, option},
};

/// Covers the network, TLS and signing in.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Names, comments and cells can be as long as whoever made them liked.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// What every statement of ours is written for, whatever the server's defaults are.
const SESSION_SETTINGS: &str = "set quoted_identifier, ansi_nulls, ansi_padding, ansi_warnings, \
     arithabort, concat_null_yields_null on; set numeric_roundabort, implicit_transactions off; \
     set textsize 2147483647";

/// Opens server connections, signing in afresh each time.
pub(crate) struct Connector {
    context: ClientContext,
    /// The real name, because that is what TLS checks.
    host: String,
    /// Where the host is, or the tunnel to it.
    address: String,
    sign_in: SignIn,
    credentials: Arc<dyn Credentials>,
}

pub(crate) struct Connection {
    pub client: Client,
    pub server: ServerInfo,
    pub id: ServerConnectionId,
}

impl Connector {
    pub(crate) fn new(request: ConnectRequest) -> Result<Self, SpecError> {
        let endpoint = endpoint(&request.connection.target)?;
        let address = match request.dial {
            Some(dial) => tcp(&dial.ip().to_string(), dial.port()),
            None => tcp(&endpoint.host, endpoint.port),
        };
        Ok(Self {
            context: context(&request, endpoint),
            host: endpoint.host.clone(),
            address,
            sign_in: request.connection.sign_in,
            credentials: request.credentials,
        })
    }

    pub(crate) async fn open(&self) -> Result<Connection, EngineError> {
        let mut context = self.context.clone();
        match self.sign_in {
            SignIn::None => {}
            SignIn::Password | SignIn::AwsIam { .. } => {
                let password = self.credentials.password().await?;
                password.expose_secret().clone_into(&mut context.password);
            }
        }
        let opened = timeout(CONNECT_TIMEOUT, Box::pin(self.connect(context))).await;
        opened.or(Err(EngineError::Unreachable {
            host: self.host.clone(),
        }))?
    }

    async fn connect(&self, context: ClientContext) -> Result<Connection, EngineError> {
        let provider = TdsConnectionProvider {};
        let tds = Box::pin(provider.create_client(context, &self.address, None))
            .await
            .map_err(|error| while_connecting(&error, &self.host))?;
        let mut client = Client {
            tds: Box::new(tds),
            is_waiting: false,
        };
        let prepared = async {
            client.run(SESSION_SETTINGS).await?;
            let about =
                "select cast(serverproperty('ProductVersion') as nvarchar(128)), suser_sname()";
            client.rows(Query::of(about)).await
        };
        let about = prepared
            .await
            .map_err(|error| during_own_query(&error, CONNECT_TIMEOUT))?;
        let text = |place| about.first().and_then(|row| row.optional_text(place).ok()?);
        Ok(Connection {
            client,
            server: ServerInfo {
                version: text(0).unwrap_or_else(|| "unknown".to_owned()),
                signed_in_as: text(1),
            },
            id: ServerConnectionId::generate(),
        })
    }
}

impl Connection {
    /// Has the server roll back an open transaction before this returns.
    pub(crate) async fn close(mut self) {
        let goodbye = async {
            if self.client.tds.has_active_transaction() {
                self.client.run(ROLL_BACK).await?;
            }
            Ok::<_, SqlServerError>(self.client.tds.close_connection().await?)
        };
        // The socket closes in any case, and then the server rolls back by itself.
        drop(timeout(CONNECT_TIMEOUT, goodbye).await);
    }
}

pub(crate) const ROLL_BACK: &str = "if @@trancount > 0 rollback transaction";

/// Takes one statement at a time. When a call is dropped, so must this be: what is left of the
/// answer would be taken for the next one. The server stops when the socket closes.
pub(crate) struct Client {
    pub tds: Box<TdsClient>,
    /// Stays true when the call that waited was dropped.
    pub is_waiting: bool,
}

/// A query of ours, with the values for `@p0`, `@p1` and so on.
pub(crate) struct Query {
    pub sql: String,
    pub parameters: Vec<SqlType>,
}

impl Query {
    pub(crate) fn of(sql: &str) -> Self {
        Self {
            sql: sql.to_owned(),
            parameters: vec![],
        }
    }
}

impl Client {
    /// For a statement without an answer.
    pub(crate) async fn run(&mut self, sql: &str) -> Result<(), SqlServerError> {
        self.rows(Query::of(sql)).await.map(|_| ())
    }

    /// The rows of the last result there is.
    pub(crate) async fn rows(&mut self, query: Query) -> Result<Vec<Row>, SqlServerError> {
        Ok(self.answer(query).await?.rows)
    }

    pub(crate) async fn answer(&mut self, query: Query) -> Result<Answer, SqlServerError> {
        self.is_waiting = true;
        let outcome = Box::pin(self.read(query)).await;
        if self.tds.has_open_batch() {
            Box::pin(self.tds.abandon_query(0)).await?;
        }
        self.is_waiting = false;
        self.tds.take_info_messages();
        outcome
    }

    async fn read(&mut self, query: Query) -> Result<Answer, SqlServerError> {
        let mut step = self.send(query).await?;
        let mut answer = Answer::default();
        let mut room = MAX_ANSWER_BYTES;
        loop {
            match step {
                StatementResult::End => return Ok(answer),
                StatementResult::NoRows { .. } => {}
                StatementResult::Rows => {
                    answer = self.rows_of_a_result(&mut room).await?;
                }
            }
            step = self.tds.advance().await?;
        }
    }

    async fn rows_of_a_result(&mut self, room: &mut usize) -> Result<Answer, SqlServerError> {
        let columns = self.tds.get_metadata().iter().map(column).collect();
        let mut rows = vec![];
        while let Some(row) = self.next_row().await? {
            let bytes = row.0.iter().map(Value::size).sum();
            *room = room
                .checked_sub(bytes)
                .ok_or(SqlServerError::AnswerTooLarge)?;
            rows.push(row);
        }
        Ok(Answer { columns, rows })
    }

    async fn send(&mut self, query: Query) -> Result<StatementResult, Error> {
        if query.parameters.is_empty() {
            return self.tds.execute(query.sql, ()).await;
        }
        let parameters = query.parameters.into_iter().enumerate();
        let parameters = parameters
            .map(|(place, value)| {
                RpcParameter::new(Some(format!("@p{place}")), StatusFlags::NONE, value)
            })
            .collect();
        self.tds
            .execute_sp_executesql(query.sql, parameters, ())
            .await
    }

    pub(crate) async fn next_row(&mut self) -> Result<Option<Row>, Error> {
        let values = ResultSet::next_row(&mut *self.tds).await?;
        let Some(values) = values else {
            return Ok(None);
        };
        Ok(Some(Row(values.into_iter().map(decode).collect())))
    }

    pub(crate) fn is_usable(&self) -> bool {
        !self.is_waiting && !self.tds.is_connection_dead()
    }

    /// Whether the next call finds nothing of the last one.
    pub(crate) fn is_idle(&self) -> bool {
        self.is_usable() && !self.tds.has_open_batch() && !self.tds.has_active_transaction()
    }
}

#[derive(Default)]
pub(crate) struct Answer {
    pub columns: Vec<datawicket_core::engine::Column>,
    pub rows: Vec<Row>,
}

pub(crate) struct Row(pub Vec<Value>);

impl Row {
    fn value(&self, place: usize) -> Result<&Value, SqlServerError> {
        self.0.get(place).ok_or(SqlServerError::UnexpectedAnswer)
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "every other value is one that our queries do not ask for"
    )]
    pub(crate) fn optional_text(&self, place: usize) -> Result<Option<String>, SqlServerError> {
        match self.value(place)? {
            Value::Text(text) => Ok(Some(text.clone())),
            Value::Null => Ok(None),
            _ => Err(SqlServerError::UnexpectedAnswer),
        }
    }

    pub(crate) fn text(&self, place: usize) -> Result<String, SqlServerError> {
        self.optional_text(place)?
            .ok_or(SqlServerError::UnexpectedAnswer)
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "every other value is one that our queries do not ask for"
    )]
    pub(crate) fn optional_integer(&self, place: usize) -> Result<Option<i64>, SqlServerError> {
        match self.value(place)? {
            Value::Int32(number) => Ok(Some((*number).into())),
            Value::Int64(number) => Ok(Some(*number)),
            Value::Bool(truth) => Ok(Some((*truth).into())),
            Value::Null => Ok(None),
            _ => Err(SqlServerError::UnexpectedAnswer),
        }
    }

    pub(crate) fn integer(&self, place: usize) -> Result<i64, SqlServerError> {
        self.optional_integer(place)?
            .ok_or(SqlServerError::UnexpectedAnswer)
    }

    pub(crate) fn flag(&self, place: usize) -> Result<bool, SqlServerError> {
        Ok(self.optional_integer(place)?.unwrap_or_default() != 0)
    }
}

/// Several hosts would need a tunnel for each. A backslash would name an instance, whose port
/// another service on the host knows.
pub(crate) fn endpoint(target: &Target) -> Result<&HostPort, SpecError> {
    match target.hosts.as_slice() {
        [endpoint]
            if endpoint.port != 0
                && !endpoint.host.is_empty()
                && !endpoint.host.contains(['\\', ',', ';', '/']) =>
        {
            Ok(endpoint)
        }
        _ => Err(SpecError::UnknownUrl),
    }
}

fn tcp(host: &str, port: u16) -> String {
    format!("tcp:{host},{port}")
}

fn context(request: &ConnectRequest, endpoint: &HostPort) -> ClientContext {
    let target = &request.connection.target;
    let mut context = ClientContext::default();
    context
        .application_name
        .clone_from(&request.application_name);
    context.user_name = target.user.clone().unwrap_or_default();
    context.database = target.database.clone().unwrap_or_default();
    context.login_server_name = Some(endpoint.host.clone());
    context.encryption_options =
        encryption(&request.connection.tls, (target, endpoint, request.dial));
    // It would sign in again without a word, and the tab's transaction would be gone.
    context.connect_retry_count = 0;
    let seconds = NonZeroU64::new(CONNECT_TIMEOUT.as_secs()).map_or(1, NonZeroU64::get);
    context.connect_timeout = u32::try_from(seconds).unwrap_or(u32::MAX);
    let is_read_only = option(&target.options, "applicationintent")
        .is_some_and(|intent| intent.eq_ignore_ascii_case("readonly"));
    if is_read_only {
        context.application_intent = ApplicationIntent::ReadOnly;
    }
    context
}

fn encryption(
    tls: &Tls,
    (target, endpoint, dial): (&Target, &HostPort, Option<SocketAddr>),
) -> EncryptionOptions {
    let mut options = EncryptionOptions::new();
    options.mode = match tls {
        // The password still goes encrypted, if the server can do that.
        Tls::Off => EncryptionSetting::PreferOff,
        Tls::Unverified | Tls::Verified { .. } if is_strict(target) => EncryptionSetting::Strict,
        Tls::Unverified | Tls::Verified { .. } => EncryptionSetting::On,
    };
    match tls {
        Tls::Off => {}
        Tls::Unverified => options.trust_server_certificate = true,
        // The driver takes no authority of its own, so this is the server's own certificate.
        Tls::Verified {
            root_certificate: Some(path),
        } => options.server_certificate = Some(path.clone()),
        Tls::Verified {
            root_certificate: None,
        } if dial.is_some() => options.host_name_in_cert = Some(endpoint.host.clone()),
        Tls::Verified {
            root_certificate: None,
        } => {}
    }
    options
}
