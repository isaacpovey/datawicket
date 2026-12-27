use std::{net::SocketAddr, num::NonZeroU64, ops::Range, sync::Arc, time::Duration};

use async_trait::async_trait;
use secrecy::SecretString;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef, TypeShare},
    connection::{
        Connection, EngineId, RouteKind, ServerConnectionId, SignIn, SignInKind, TabId, Target, Tls,
    },
    edit::{PlannedEdit, RowEdit},
    operation::Operation,
    value::Value,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Sql,
    JavaScript,
}

#[derive(Debug, Clone)]
pub struct EngineDescriptor {
    pub id: EngineId,
    pub name: &'static str,
    /// Key into the UI's icon set.
    pub logo: &'static str,
    pub language: Language,
    pub url_schemes: &'static [&'static str],
    pub default_port: u16,
    pub sign_ins: &'static [SignInKind],
    pub routes: &'static [RouteKind],
    pub iam_region: IamRegion,
    pub returns: Returns,
    pub databases: DatabaseChoice,
    pub schemas: SchemaChoice,
    pub routing: Routing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Routing {
    None,
    Replica,
    ReadPreference,
}

/// Whether signing in with AWS IAM depends on a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IamRegion {
    /// A token is signed for one region.
    Used,
    /// The AWS keys are sent as they are.
    Unused,
}

/// What a run gives back, and so how a console shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    /// One table for each statement.
    Rows,
    /// Named values, and what each operation of the script read.
    Documents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseChoice {
    /// Fixed when connecting. A request that names a database is refused.
    OnePerConnection,
    OnePerRun {
        /// Used when neither the request nor the connection names one.
        default: &'static str,
    },
}

impl DatabaseChoice {
    /// Where a run that names no database starts. `None` when no run can name one.
    pub fn default_on(self, connection: &Connection) -> Option<String> {
        match self {
            Self::OnePerConnection => None,
            Self::OnePerRun { default } => {
                let own = connection.target.database.as_deref();
                Some(own.unwrap_or(default).to_owned())
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaChoice {
    /// A request that names a schema is refused.
    None,
    /// Each run can name one. Another one than before starts the tab afresh.
    OnePerTab,
}

/// One database type. Adding a type means implementing this and [`Session`],
/// then adding one line to the registry in the app.
#[async_trait]
pub trait Engine: Send + Sync {
    fn descriptor(&self) -> &EngineDescriptor;

    fn parse_url(&self, url: &str) -> Result<ParsedUrl, SpecError>;

    /// Rejects combinations this engine cannot do, before saving.
    fn validate(&self, connection: &Connection) -> Result<(), SpecError>;

    /// The byte range of each statement, in order, for running one at a time.
    /// Statements that do not parse have a range too, and a script is one range.
    fn statements(&self, source: &str) -> Vec<Range<usize>>;

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError>;
}

#[derive(Debug, Clone)]
pub struct ParsedUrl {
    pub target: Target,
    pub tls: Tls,
    pub sign_in: SignIn,
    pub password: Option<SecretString>,
}

pub struct ConnectRequest {
    pub connection: Connection,
    /// Set when a tunnel is open. Dial this, but keep the real host for TLS.
    pub dial: Option<SocketAddr>,
    pub credentials: Arc<dyn Credentials>,
    pub application_name: String,
}

/// Asked every time a socket signs in, because AWS tokens expire after minutes.
#[async_trait]
pub trait Credentials: Send + Sync {
    /// The Keychain password, or a freshly signed RDS token.
    async fn password(&self) -> Result<SecretString, EngineError>;

    /// Raw AWS keys for engines that sign requests themselves, such as MongoDB.
    async fn aws_keys(&self) -> Result<AwsKeys, EngineError>;
}

#[derive(Debug, Clone)]
pub struct AwsKeys {
    pub access_key_id: String,
    pub secret_access_key: SecretString,
    pub session_token: Option<SecretString>,
    pub expires_at: Option<OffsetDateTime>,
}

/// One open connection for one owner. People and agents never share a session.
#[async_trait]
pub trait Session: Send + Sync {
    /// The same session with reads forced to the writer, when routing is configured.
    fn writer(&self) -> Option<Arc<dyn Session>> {
        None
    }

    async fn server(&self) -> Result<ServerInfo, EngineError>;

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError>;

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError>;

    /// Everything the editor needs to suggest names. `None` returns all declared objects.
    /// Engines that infer fields by sampling only sample the objects asked for.
    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError>;

    /// Source that would recreate the object, when the engine has one.
    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError>;

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError>;

    /// The same query as text, for "Open as query".
    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError>;

    /// An exact count, which can take long. It holds up neither pages nor edits, and dropping it
    /// stops it on the server.
    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError>;

    /// Text for a filter, which [`Self::browse`] and [`Self::count`] read back as these
    /// conditions. Refuses a field that no filter can name and a value that none can hold.
    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError>;

    /// What this source will do, as far as can be known without running it. In a tab it waits for
    /// its turn like a run, and leaves the tab as it was. Dropping it stops it.
    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError>;

    /// Reports whether a read depends on this tab's server connection.
    async fn prepare_route(&self, request: PrepareRequest<'_>) -> Result<RoutePlan, EngineError> {
        self.prepare(request).await.map(RoutePlan::Independent)
    }

    /// Calls `gate.admit` before every operation it sends to the server, for one at a time. Once
    /// it is admitted, [`RunEvent::Started`] tells about it before the gate is asked about the
    /// next one, or the run ends.
    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError>;

    /// Counts and samples what a change would touch. Never changes data.
    /// Calls `gate.admit` before every query it builds. Counts nothing for an operation whose
    /// rows depend on what comes before it.
    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError>;

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError>;

    /// All or nothing where the server supports transactions.
    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError>;

    /// Ends the tab's own server connection, and with it any open transaction.
    async fn close_tab(&self, tab: TabId);

    async fn close(&self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub version: String,
    pub signed_in_as: Option<String>,
}

pub enum RoutePlan {
    /// The labels decide whether a reader can handle it.
    Independent(Prepared),
    /// A transaction or session state requires this server connection.
    Pinned(Prepared),
}

#[derive(Clone, Copy)]
pub struct PrepareRequest<'a> {
    pub source: &'a str,
    /// `None` for a run that gets a tab of its own, where no earlier run changed anything.
    pub place: Option<Place<'a>>,
}

/// The tab a run would use, whose `set` and temporary objects decide what a name stands for.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub tab: TabId,
    /// As in the [`RunRequest`] that may follow.
    pub schema: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// Of a script, the first stands for all of it. The others are changes that its text names,
    /// for a person to read. It can make others, and need not make these.
    pub operations: Vec<Operation>,
    /// False for scripts, where later operations depend on earlier results.
    /// The gate sees the real operations while the script runs.
    pub complete: bool,
    /// Of the tab, where an engine keeps one for it.
    pub on: Option<ServerConnectionId>,
}

pub struct PreviewRequest {
    pub operation: Operation,
    /// As in the [`RunRequest`] it came from.
    pub database: Option<String>,
    pub before: Before,
    pub gate: Arc<dyn Gate>,
}

/// What runs before the operation, in the same source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Before {
    OnlyReads,
    /// Its rows may be others by then, and a name in it may mean another table.
    MayChange,
}

impl Before {
    pub fn of(earlier: &[Operation]) -> Self {
        let start = Self::OnlyReads;
        earlier.iter().fold(start, Self::and_then)
    }

    /// What comes before the operation after this one.
    #[must_use]
    pub fn and_then(self, operation: &Operation) -> Self {
        match self {
            Self::OnlyReads if operation.is_plain_read() => Self::OnlyReads,
            Self::OnlyReads | Self::MayChange => Self::MayChange,
        }
    }
}

pub struct EditRequest {
    pub edits: Vec<RowEdit>,
    pub gate: Arc<dyn Gate>,
}

pub struct RunRequest {
    /// Runs in the same tab share a server connection, so `set` and temporary tables last.
    pub tab: TabId,
    pub source: String,
    /// Where the source starts out. `None` is the connection's own.
    pub database: Option<String>,
    /// The only one, besides the server's own, where a tab looks for a name without a schema when
    /// it starts. Naming another one than the run before ends the tab's server connection and
    /// starts a new one, but is refused while a transaction is open. `None` is as the server has it.
    pub schema: Option<String>,
    /// From [`Prepared::on`] or [`RunEvent::Started`]. Once the tab has another one or none, where
    /// the same names can mean something else, the run fails with [`EngineError::Reconnected`].
    pub on: Option<ServerConnectionId>,
    pub limits: Limits,
    pub read_only: bool,
    pub gate: Arc<dyn Gate>,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub rows: NonZeroU64,
    /// `None` when the rows go to a file as they come. Then [`Returned`] only counts.
    pub bytes: Option<NonZeroU64>,
    pub time: Duration,
}

pub struct RunHandle {
    pub events: mpsc::Receiver<RunEvent>,
}

/// The same check for people and agents. The console's gate allows what the
/// connection's read-only switch allows; an agent's gate asks the broker.
#[async_trait]
pub trait Gate: Send + Sync {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("denied")]
    Denied,
    /// The run stops here. Approval runs the source again from the start, so the
    /// broker refuses to offer approval if this run has already changed data.
    #[error("needs approval")]
    NeedsApproval(Box<Operation>),
}

#[derive(Debug, Clone)]
pub enum RunEvent {
    Started {
        index: usize,
        operation: Operation,
        /// As in [`Prepared::on`].
        on: Option<ServerConnectionId>,
    },
    Columns(Vec<Column>),
    Rows(Vec<Vec<Value>>),
    /// What a script left in a variable, or its last expression.
    Result {
        label: String,
        value: Value,
    },
    /// The next items of the list in the last [`Self::Result`]. Only when [`Limits::bytes`] is
    /// `None`, where a list can be larger than memory.
    MoreItems(Vec<Value>),
    Print(String),
    Notice(String),
    /// Not sent for an operation that failed or was cut off, which may still have written.
    OperationDone {
        index: usize,
        affected: Option<u64>,
        took: Duration,
        /// What a script got back. `None` when the operation's rows arrive as [`Self::Rows`].
        returned: Option<Returned>,
    },
    /// Always the last event.
    Finished(Result<RunSummary, EngineError>),
}

impl RunEvent {
    /// How many rows or documents this event shows.
    pub fn rows(&self) -> usize {
        match self {
            Self::Rows(rows) => rows.len(),
            Self::MoreItems(items) => items.len(),
            Self::Result {
                value: Value::Array(items),
                ..
            } => items.len(),
            Self::Result {
                value: Value::Document(_),
                ..
            } => 1,
            Self::Result { .. }
            | Self::Started { .. }
            | Self::Columns(_)
            | Self::Print(_)
            | Self::Notice(_)
            | Self::OperationDone { .. }
            | Self::Finished(_) => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Returned {
    /// How many values the script got.
    pub count: u64,
    /// The first of them. Fewer than `count` once the operations of the run have used up the
    /// memory they share, and none without a limit on bytes.
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub type_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunSummary {
    pub returned: u64,
    pub truncated: bool,
    pub took: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub matched: Matched,
    pub columns: Vec<PreviewColumn>,
    pub sample: Vec<PreviewRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matched {
    Exact(u64),
    /// Counted, but the filter asks for something such as the time. It can match other rows when
    /// it runs, so this is not how many will change.
    WhenCounted(u64),
    Estimate(u64),
    Unknown,
    /// Unknown, because of [`Before::MayChange`].
    DependsOnEarlier,
}

impl Preview {
    /// Without any rows to show.
    pub fn without_rows(matched: Matched) -> Self {
        Self {
            matched,
            columns: vec![],
            sample: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewColumn {
    pub name: String,
    pub types: Vec<TypeShare>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewRow {
    pub before: Vec<Value>,
    pub after: Option<Vec<Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpecError {
    #[error("not a URL this engine understands")]
    UnknownUrl,
    #[error("{0:?} sign-in is not supported here")]
    SignIn(SignInKind),
    #[error("{0:?} route is not supported here")]
    Route(RouteKind),
    #[error("this sign-in needs verified TLS")]
    NeedsVerifiedTls,
    #[error("remove the user name and password from the URL")]
    EmbeddedCredentials,
    #[error("the AWS region is missing")]
    MissingRegion,
    #[error("the user name is missing")]
    MissingUser,
    /// Holds the option's name, never its value.
    #[error("the option {0} disagrees with the other settings")]
    ConflictingOption(String),
}

/// Why a server was asked to stop a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    /// After this much time.
    TimedOut(Duration),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("cannot reach {host}")]
    Unreachable { host: String },
    #[error("the server refused the sign-in")]
    SignInRefused,
    #[error("the AWS session for {profile} has expired")]
    AwsSessionExpired { profile: String },
    /// `aws` or `session-manager-plugin` is not installed.
    #[error("{0} is not installed")]
    MissingTool(&'static str),
    #[error("the certificate does not match {host}")]
    Certificate { host: String },
    #[error("cancelled")]
    Cancelled,
    #[error("stopped after {0:?}")]
    TimedOut(Duration),
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// `position` is a byte offset into the source.
    #[error("{message}")]
    Query {
        message: String,
        code: Option<String>,
        position: Option<usize>,
    },
    #[error("someone else changed this row")]
    EditConflict {
        /// Its place in [`EditRequest::edits`].
        edit: usize,
    },
    /// The server has no transactions, so the edits before the one that failed stay.
    #[error("{saved} of the changes were saved, then: {error}")]
    PartlySaved {
        saved: usize,
        /// May hold the server's own words, so it is never logged.
        error: Box<EngineError>,
    },
    /// This object or server cannot do that, such as editing a table with no key. Agents read the
    /// text, so it names nothing from the connection.
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("the connection was lost")]
    Lost,
    /// The run was meant for [`RunRequest::on`], or for a transaction that may have been open in
    /// the tab when an earlier session ended. Nothing of it was sent, and the session goes on.
    #[error("this tab has another server connection now")]
    Reconnected,
    /// The connection was given up, because the server did not confirm that it stopped. As with
    /// [`Self::Lost`], it may have finished the run.
    #[error("the server did not confirm that it stopped")]
    StopUnconfirmed(Stop),
    /// For display only. Give a failure its own variant as soon as any code acts on it.
    #[error("{0}")]
    Driver(String),
}
