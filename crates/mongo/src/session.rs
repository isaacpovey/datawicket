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
        let options = timeout_at(deadline, ClientOptions::parse(settings))
            .await
            .or(Err(failures.unreachable()))?
            .map_err(|error| failures.explain(&error))?;
        let default_database = default_database(&request.connection.target);
        let session = Self {
            client: Mutex::new(Some(client(options, &failures)?)),
            failures,
            scripts: Scripts::on(&default_database),
            catalog: Catalog::of(default_database),
            pages: Semaphore::new(1),
            counts: Semaphore::new(1),
            closed: CancellationToken::new(),
        };
        let answer = timeout_at(deadline, session.server())
            .await
            .unwrap_or_else(|_| Err(session.failures.unreachable()));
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
            .map_err(|error| self.failures.explain(&error))
    }

    /// Closing the session ends every call, and so does its time limit, whatever it waits for.
    async fn until_closed<T>(
        &self,
        answer: impl Future<Output = Result<T, CatalogError>>,
    ) -> Result<T, EngineError> {
        select! {
            () = self.closed.cancelled() => Err(EngineError::Lost),
            answer = timeout(TIME_LIMIT, answer) => answer
                .unwrap_or(Err(CatalogError::TimedOut))
                .map_err(|error| error.explain(&self.failures)),
        }
    }

    fn call(&self) -> Result<Call, EngineError> {
        self.client().map(Call::on)
    }

    fn connected(&self) -> Result<Connected, EngineError> {
        Ok(Connected {
            client: self.client()?,
            failures: Arc::clone(&self.failures),
            closed: self.closed.clone(),
        })
    }

    fn client(&self) -> Result<Client, EngineError> {
        self.slot().clone().ok_or(EngineError::Lost)
    }

    /// Nothing in here can be left half changed by a panic.
    fn slot(&self) -> MutexGuard<'_, Option<Client>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn client(mut options: ClientOptions, failures: &Arc<Failures>) -> Result<Client, EngineError> {
    let watcher = Arc::clone(failures);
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
            .unwrap_or_else(|_| Err(self.failures.unreachable()))
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        let call = self.call()?;
        self.until_closed(self.catalog.list(call.reader())).await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        let call = self.call()?;
        self.until_closed(Box::pin(self.catalog.describe(call.reader(), object)))
            .await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        let call = self.call()?;
        self.until_closed(self.catalog.completion_data(call.reader(), objects))
            .await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        let call = self.call()?;
        self.until_closed(self.catalog.definition(call.reader(), object))
            .await
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        let call = self.call()?;
        let browsing = Browsing {
            request,
            gate: &ReadsOnly,
        };
        let page = async {
            let _turn = self.pages.acquire().await.or(Err(CatalogError::Closed))?;
            self.catalog.page(call.reader(), browsing).await
        };
        self.until_closed(page).await
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        self.catalog
            .browse_source(request)
            .map_err(|error| error.explain(&self.failures))
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        let call = self.call()?;
        let counting = Counting {
            request,
            gate: &ReadsOnly,
        };
        let count = async {
            let _turn = self.counts.acquire().await.or(Err(CatalogError::Closed))?;
            self.catalog.count(call.reader(), counting).await
        };
        self.until_closed(count).await
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        filter_source(request).map_err(|error| error.explain(&self.failures))
    }

    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError> {
        without_schema(request.place.and_then(|place| place.schema))?;
        Ok(prepare(request.source))
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        without_schema(request.schema.as_deref())?;
        self.scripts.run(self.connected()?, request)
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        if request.before == Before::MayChange {
            return Ok(Preview::without_rows(Matched::DependsOnEarlier));
        }
        self.scripts.preview(self.connected()?, request).await
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        plan(edits, self.scripts.default_database())
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        let saving = Saving {
            connected: self.connected()?,
            default_database: self.scripts.default_database().to_owned(),
        };
        saving.save(request).await
    }

    /// Tabs share the one client, so there is nothing to end.
    async fn close_tab(&self, _tab: TabId) {}

    async fn close(&self) {
        self.closed.cancel();
        self.pages.close();
        self.counts.close();
        self.catalog.forget_samples();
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
            client: Mutex::new(Client::with_options(ClientOptions::default()).ok()),
            failures: Arc::new(Failures::of("localhost".to_owned())),
            catalog: Catalog::of("activity".to_owned()),
            pages: Semaphore::new(1),
            counts: Semaphore::new(1),
            scripts: Scripts::on("activity"),
            closed: CancellationToken::new(),
        };
        let _turn = session.pages.acquire().await.unwrap();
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
