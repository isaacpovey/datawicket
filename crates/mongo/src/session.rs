use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use aws_credential_types::provider::SharedCredentialsProvider;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::{Route, SignIn, TabId, Target},
    edit::{PlannedEdit, RowEdit},
    engine::{
        Before, ConnectRequest, EditRequest, EngineError, Matched, PrepareRequest, Prepared,
        Preview, PreviewRequest, RunHandle, RunRequest, ServerInfo, Session, SpecError,
    },
};
use mongodb::{
    Client,
    bson::{Document, doc},
    event::EventHandler,
    options::{
        ClientOptions, ConnectionString, Credential, HostInfo, ReadPreference, SelectionCriteria,
    },
};
use secrecy::ExposeSecret;
use tokio::{
    select,
    sync::Semaphore,
    time::{Instant, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;

use crate::{
    aws::AwsKeySource,
    catalog::{
        Browsing, Call, Catalog, CatalogError, Counting, ReadsOnly, TIME_LIMIT, filter_source,
    },
    edits::{Saving, plan},
    error::{Failures, malformed_answer},
    script::{Connected, Scripts, prepare},
    settings::settings,
};

/// Covers the SRV lookup, the network, TLS and signing in.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Closing says goodbye to the server, which may no longer answer.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// What the shell and the drivers use when a connection names no database.
pub(crate) const DEFAULT_DATABASE: &str = "test";

pub(crate) struct MongoSession {
    shared: Arc<Shared>,
    reads: Option<SelectionCriteria>,
}

struct Shared {
    /// `None` once the session is closed.
    client: Mutex<Option<Client>>,
    failures: Arc<Failures>,
    catalog: Catalog,
    scripts: Scripts,
    /// Pages may be slow, so they take turns and leave the other connections to the catalog.
    pages: Semaphore,
    /// So do counts, without holding up the pages.
    counts: Semaphore,
    closed: CancellationToken,
}

impl MongoSession {
    pub(crate) async fn open(request: ConnectRequest) -> Result<Self, EngineError> {
        let failures = Arc::new(Failures::of(host_names(&request.connection.target)));
        let settings = prepared_settings(&request, &failures).await?;
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let mut options = timeout_at(deadline, ClientOptions::parse(settings))
            .await
            .or(Err(failures.unreachable()))?
            .map_err(|error| failures.explain(&error))?;
        let default_database = default_database(&request.connection.target);
        // Keep the client's own default on the primary, including for transactions.
        let reads = options.selection_criteria.take();
        let session = Self {
            reads,
            shared: Arc::new(Shared {
                client: Mutex::new(Some(client(options, &failures)?)),
                failures,
                scripts: Scripts::on(&default_database),
                catalog: Catalog::of(default_database),
                pages: Semaphore::new(1),
                counts: Semaphore::new(1),
                closed: CancellationToken::new(),
            }),
        };
        let answer = timeout_at(deadline, session.server())
            .await
            .unwrap_or_else(|_| Err(session.shared.failures.unreachable()));
        match answer {
            Ok(_) => Ok(session),
            Err(error) => {
                session.close().await;
                Err(error)
            }
        }
    }

    async fn admin_command(&self, command: Document) -> Result<Document, EngineError> {
        let client = self.client()?;
        // Without a primary, a replica set can still say who it is
        let any_server =
            SelectionCriteria::ReadPreference(ReadPreference::Nearest { options: None });
        client
            .database("admin")
            .run_command(command)
            .selection_criteria(any_server)
            .await
            .map_err(|error| self.shared.failures.explain(&error))
    }

    /// Closing the session ends every call, and so does its time limit, whatever it waits for.
    async fn until_closed<T>(
        &self,
        answer: impl Future<Output = Result<T, CatalogError>>,
    ) -> Result<T, EngineError> {
        select! {
            () = self.shared.closed.cancelled() => Err(EngineError::Lost),
            answer = timeout(TIME_LIMIT, answer) => answer
                .unwrap_or(Err(CatalogError::TimedOut))
                .map_err(|error| error.explain(&self.shared.failures)),
        }
    }

    fn call(&self) -> Result<Call, EngineError> {
        Ok(Call::on((self.client()?, self.reads.clone())))
    }

    fn connected(&self, reads: Option<SelectionCriteria>) -> Result<Connected, EngineError> {
        Ok(Connected {
            reads,
            client: self.client()?,
            failures: Arc::clone(&self.shared.failures),
            closed: self.shared.closed.clone(),
        })
    }

    fn client(&self) -> Result<Client, EngineError> {
        self.slot().clone().ok_or(EngineError::Lost)
    }

    /// Nothing in here can be left half changed by a panic.
    fn slot(&self) -> MutexGuard<'_, Option<Client>> {
        self.shared
            .client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn client(mut options: ClientOptions, failures: &Arc<Failures>) -> Result<Client, EngineError> {
    let watcher = Arc::clone(failures);
    options.cmap_event_handler = Some(EventHandler::callback(crate::script::checked_out));
    options.sdam_event_handler = Some(EventHandler::callback(move |event| watcher.watch(&event)));
    Client::with_options(options).map_err(|error| failures.explain(&error))
}

fn default_database(target: &Target) -> String {
    let named = target.database.as_deref();
    named.unwrap_or(DEFAULT_DATABASE).to_owned()
}

fn host_names(target: &Target) -> String {
    let names: Vec<_> = target.hosts.iter().map(|at| at.host.as_str()).collect();
    names.join(", ")
}

/// The checked settings, plus where to dial and what to sign in with.
async fn prepared_settings(
    request: &ConnectRequest,
    failures: &Arc<Failures>,
) -> Result<ConnectionString, EngineError> {
    let unsupported = |error: SpecError| EngineError::Unsupported(error.to_string());
    let mut settings = settings(&request.connection).map_err(unsupported)?;
    settings.app_name = Some(request.application_name.clone());
    match (&request.connection.route, request.dial) {
        (Route::Direct, None) => {}
        (Route::Ssh { .. }, Some(dial)) => {
            settings.host_info = HostInfo::HostIdentifiers(vec![dial.into()]);
        }
        // Without its tunnel, this would reach some other server by the same name
        (Route::Ssh { .. }, None) | (Route::Direct, Some(_)) | (Route::AwsSsm { .. }, _) => {
            return Err(EngineError::Unsupported("this route".to_owned()));
        }
    }
    if let Some(credential) = &mut settings.credential {
        add_secrets(credential, SecretSource { request, failures }).await?;
    }
    Ok(settings)
}

struct SecretSource<'a> {
    request: &'a ConnectRequest,
    failures: &'a Arc<Failures>,
}

async fn add_secrets(
    credential: &mut Credential,
    source: SecretSource<'_>,
) -> Result<(), EngineError> {
    let credentials = &source.request.credentials;
    match source.request.connection.sign_in {
        SignIn::None => {}
        SignIn::Password => {
            let password = credentials.password().await?;
            credential.password = Some(password.expose_secret().to_owned());
        }
        SignIn::AwsIam { .. } => {
            let keys = AwsKeySource {
                credentials: Arc::clone(credentials),
                failures: Arc::clone(source.failures),
            };
            credential.aws_credential_provider = Some(SharedCredentialsProvider::new(keys));
        }
    }
    Ok(())
}

struct Answers {
    build_info: Document,
    connection_status: Document,
}

/// `None` when the server leaves out something it always sends.
fn server_info(answers: &Answers) -> Option<ServerInfo> {
    let status = answers.connection_status.get_document("authInfo").ok()?;
    let users = status.get_array("authenticatedUsers").ok()?;
    let signed_in_as = match users.first() {
        Some(user) => Some(user.as_document()?.get_str("user").ok()?.to_owned()),
        None => None,
    };
    Some(ServerInfo {
        version: answers.build_info.get_str("version").ok()?.to_owned(),
        signed_in_as,
    })
}

fn without_schema(chosen: Option<&str>) -> Result<(), EngineError> {
    match chosen {
        None => Ok(()),
        Some(_) => Err(EngineError::Unsupported("choosing a schema".to_owned())),
    }
}

#[async_trait]
impl Session for MongoSession {
    fn writer(&self) -> Option<Arc<dyn Session>> {
        self.reads.as_ref()?;
        Some(Arc::new(Self {
            shared: Arc::clone(&self.shared),
            reads: None,
        }))
    }

    async fn server(&self) -> Result<ServerInfo, EngineError> {
        let answers = async {
            let answers = Answers {
                build_info: self.admin_command(doc! { "buildInfo": 1 }).await?,
                connection_status: self.admin_command(doc! { "connectionStatus": 1 }).await?,
            };
            server_info(&answers).ok_or_else(malformed_answer)
        };
        timeout(CONNECT_TIMEOUT, answers)
            .await
            .unwrap_or_else(|_| Err(self.shared.failures.unreachable()))
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        let call = self.call()?;
        self.until_closed(self.shared.catalog.list(call.reader()))
            .await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        let call = self.call()?;
        self.until_closed(Box::pin(
            self.shared.catalog.describe(call.reader(), object),
        ))
        .await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        let call = self.call()?;
        self.until_closed(self.shared.catalog.completion_data(call.reader(), objects))
            .await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        let call = self.call()?;
        self.until_closed(self.shared.catalog.definition(call.reader(), object))
            .await
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        let call = self.call()?;
        let browsing = Browsing {
            request,
            gate: &ReadsOnly,
        };
        let page = async {
            let _turn = self
                .shared
                .pages
                .acquire()
                .await
                .or(Err(CatalogError::Closed))?;
            self.shared.catalog.page(call.reader(), browsing).await
        };
        self.until_closed(page).await
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        self.shared
            .catalog
            .browse_source(request)
            .map_err(|error| error.explain(&self.shared.failures))
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        let call = self.call()?;
        let counting = Counting {
            request,
            gate: &ReadsOnly,
        };
        let count = async {
            let _turn = self
                .shared
                .counts
                .acquire()
                .await
                .or(Err(CatalogError::Closed))?;
            self.shared.catalog.count(call.reader(), counting).await
        };
        self.until_closed(count).await
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        filter_source(request).map_err(|error| error.explain(&self.shared.failures))
    }

    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError> {
        without_schema(request.place.and_then(|place| place.schema))?;
        Ok(prepare(request.source))
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        without_schema(request.schema.as_deref())?;
        self.shared
            .scripts
            .run(self.connected(self.reads.clone())?, request)
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        if request.before == Before::MayChange {
            return Ok(Preview::without_rows(Matched::DependsOnEarlier));
        }
        self.shared
            .scripts
            .preview(self.connected(None)?, request)
            .await
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        plan(edits, self.shared.scripts.default_database())
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        let saving = Saving {
            connected: self.connected(None)?,
            default_database: self.shared.scripts.default_database().to_owned(),
        };
        saving.save(request).await
    }

    /// Tabs share the one client, so there is nothing to end.
    async fn close_tab(&self, _tab: TabId) {}

    async fn close(&self) {
        self.shared.closed.cancel();
        self.shared.pages.close();
        self.shared.counts.close();
        self.shared.catalog.forget_samples();
        let client = self.slot().take();
        if let Some(client) = client {
            // Only a shutdown stops all background work at once. After a drop, some of it still
            // holds a socket for ten seconds.
            timeout(CLOSE_TIMEOUT, client.shutdown().immediate(true))
                .await
                .unwrap_or(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use datawicket_core::catalog::ObjectKind;
    use mongodb::bson::{Bson, bson};

    use super::*;

    #[test]
    fn an_answer_with_something_missing_is_malformed() {
        let build = doc! { "version": "8.0.0" };
        let users = |users: Bson| doc! { "authInfo": { "authenticatedUsers": users } };
        let info = |user: Option<&str>| {
            Some(ServerInfo {
                version: "8.0.0".to_owned(),
                signed_in_as: user.map(str::to_owned),
            })
        };
        for (build_info, connection_status, expected) in [
            (build.clone(), users(bson!([])), info(None)),
            (
                build.clone(),
                users(bson!([{ "user": "reader" }])),
                info(Some("reader")),
            ),
            (doc! {}, users(bson!([])), None),
            (doc! { "version": 8 }, users(bson!([])), None),
            (build.clone(), doc! {}, None),
            (build.clone(), doc! { "authInfo": {} }, None),
            (build.clone(), users(Bson::Null), None),
            (build.clone(), users(bson!(["reader"])), None),
            (build, users(bson!([{ "db": "admin" }])), None),
        ] {
            let answers = Answers {
                build_info,
                connection_status,
            };
            assert_eq!(server_info(&answers), expected);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn the_time_limit_covers_the_wait_for_a_turn() {
        let session = MongoSession {
            reads: None,
            shared: Arc::new(Shared {
                client: Mutex::new(Client::with_options(ClientOptions::default()).ok()),
                failures: Arc::new(Failures::of("localhost".to_owned())),
                catalog: Catalog::of("activity".to_owned()),
                pages: Semaphore::new(1),
                counts: Semaphore::new(1),
                scripts: Scripts::on("activity"),
                closed: CancellationToken::new(),
            }),
        };
        let _turn = session.shared.pages.acquire().await.unwrap();
        let request = BrowseRequest {
            object: ObjectRef {
                kind: ObjectKind::Collection,
                path: vec!["activity".to_owned(), "carts".to_owned()],
            },
            filter: None,
            sort: None,
            after: None,
            limit: NonZeroU32::MIN,
        };
        let page = timeout(Duration::from_secs(31), session.browse(&request)).await;
        assert!(matches!(page, Ok(Err(EngineError::TimedOut(_)))));
    }
}
