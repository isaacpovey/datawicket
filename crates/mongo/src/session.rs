use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use aws_credential_types::provider::SharedCredentialsProvider;
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::{Route, SignIn, TabId, Target},
    edit::{PlannedEdit, RowEdit},
    engine::{
        ConnectRequest, EditRequest, EngineError, Prepared, Preview, RunHandle, RunRequest,
        ServerInfo, Session, SpecError,
    },
    operation::Operation,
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
use tokio::time::{Instant, timeout, timeout_at};

use crate::{
    aws::AwsKeySource,
    error::{Failures, malformed_answer},
    settings::settings,
};

/// Covers the SRV lookup, the network, TLS and signing in.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Closing says goodbye to the server, which may no longer answer.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct MongoSession {
    /// `None` once the session is closed.
    client: Mutex<Option<Client>>,
    failures: Arc<Failures>,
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
        let session = Self::with_options(options, failures)?;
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

    fn with_options(
        mut options: ClientOptions,
        failures: Arc<Failures>,
    ) -> Result<Self, EngineError> {
        let watcher = Arc::clone(&failures);
        options.sdam_event_handler =
            Some(EventHandler::callback(move |event| watcher.watch(&event)));
        let client = Client::with_options(options).map_err(|error| failures.explain(&error))?;
        Ok(Self {
            client: Mutex::new(Some(client)),
            failures,
        })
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

    fn client(&self) -> Result<Client, EngineError> {
        self.slot().clone().ok_or(EngineError::Lost)
    }

    /// Nothing in here can be left half changed by a panic.
    fn slot(&self) -> MutexGuard<'_, Option<Client>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }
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

fn unsupported<T>(what: &str) -> Result<T, EngineError> {
    Err(EngineError::Unsupported(what.to_owned()))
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
        unsupported("listing objects")
    }

    async fn describe(&self, _object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        unsupported("describing an object")
    }

    async fn completion_data(
        &self,
        _objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        unsupported("completion")
    }

    async fn definition(&self, _object: &ObjectRef) -> Result<Option<String>, EngineError> {
        unsupported("object definitions")
    }

    async fn browse(&self, _request: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported("browsing")
    }

    fn browse_source(&self, _request: &BrowseRequest) -> Result<String, EngineError> {
        unsupported("browsing")
    }

    async fn prepare(&self, _source: &str) -> Result<Prepared, EngineError> {
        unsupported("scripts")
    }

    async fn run(&self, _request: RunRequest) -> Result<RunHandle, EngineError> {
        unsupported("scripts")
    }

    async fn preview(&self, _operation: &Operation) -> Result<Preview, EngineError> {
        unsupported("previews")
    }

    fn plan_edits(&self, _edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported("editing documents")
    }

    async fn apply_edits(&self, _request: EditRequest) -> Result<(), EngineError> {
        unsupported("editing documents")
    }

    /// Tabs share the one client, so there is nothing to end.
    async fn close_tab(&self, _tab: TabId) {}

    async fn close(&self) {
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
}
