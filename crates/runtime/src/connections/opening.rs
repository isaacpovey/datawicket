use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, ConnectionId, ReaderSource, RouteKind},
    engine::{EngineError, Routing, Session, SpecError},
};
use datawicket_store::{Area, Connections as SavedConnections, Store};
use datawicket_tunnel::TunnelError;
use futures_util::FutureExt;
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::{
    ConnectionError, Step,
    connector::{Connector, SignInTo, aws_profiles},
    credentials::Password,
    keeper::Keeper,
    routing::Routed,
    run::RunLog,
    session::OwnedSession,
    slots::{Attempt, AttemptId, Begun, Claim, Slots, Wanted, is_same_session},
    tunnels::{SharedTunnels, TunnelLease},
    usage::Usage,
};

pub(super) struct SessionManager {
    pub store: Store,
    pub saved: SavedConnections,
    pub connector: Connector,
    pub tunnels: SharedTunnels,
    pub slots: Slots,
    pub log: RunLog,
    /// Everything that holds a tunnel runs in here and stops when `quit` is cancelled.
    pub work: TaskTracker,
    pub quit: CancellationToken,
}

#[derive(Clone)]
pub struct Settings {
    pub writer: Connection,
    pub reader: Option<Arc<Connection>>,
}

impl Settings {
    pub(crate) fn saved_reader(&self) -> Option<&Connection> {
        self.writer.target.saved_reader()?;
        self.reader.as_deref()
    }

    /// The destination and environment a tab was opened for. Inline readers are part of
    /// the writer's target, but a saved reader can change without the writer changing.
    pub fn is_same_place(&self, other: &Self) -> bool {
        self.same_endpoints(other, |one, two| {
            one.id == two.id && one.environment == two.environment && is_same_session(one, two)
        })
    }

    /// Access policies and credentials can change without moving the catalog.
    pub fn has_same_catalog(&self, other: &Self) -> bool {
        self.same_endpoints(other, |one, two| {
            one.engine == two.engine && one.target == two.target && one.route == two.route
        })
    }

    fn same_endpoints(&self, other: &Self, same: fn(&Connection, &Connection) -> bool) -> bool {
        same(&self.writer, &other.writer)
            && match (self.saved_reader(), other.saved_reader()) {
                (None, None) => true,
                (Some(one), Some(two)) => same(one, two),
                _ => false,
            }
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        is_same_session(&self.writer, &other.writer)
            && match (&self.reader, &other.reader) {
                (None, None) => true,
                (Some(one), Some(two)) => is_same_session(one, two),
                _ => false,
            }
    }
}

struct Opened {
    session: Arc<dyn Session>,
    default_database: Option<String>,
    lease: Option<TunnelLease>,
    reader_lease: Option<TunnelLease>,
}

pub(super) struct Opening {
    pub manager: Arc<SessionManager>,
    pub id: AttemptId,
    pub settings: Settings,
    pub stop: CancellationToken,
}

impl Opening {
    pub(super) fn begin(self) -> Attempt {
        let work = self.manager.work.clone();
        work.track_future(self.run()).boxed().shared()
    }

    async fn run(self) -> Result<Arc<OwnedSession>, ConnectionError> {
        let _abandon = AbandonOnDrop {
            manager: Arc::clone(&self.manager),
            id: self.id,
        };
        let opened = tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(ConnectionError::ClosedWhileOpening),
            () = self.manager.settings_replaced(&self.settings) => {
                Err(ConnectionError::ClosedWhileOpening)
            }
            opened = self.connect() => opened,
        };
        match opened {
            Ok(opened) => self.keep(opened).await,
            Err(error) => {
                self.manager.slots.leave(self.id, (&error).into());
                Err(error)
            }
        }
    }

    async fn connect(&self) -> Result<Opened, ConnectionError> {
        let mut opened = self.endpoint(&self.settings.writer).await?;
        if let Some(reader) = &self.settings.reader
            && let Err(error) = self.pair(&mut opened, reader).await
        {
            opened.session.close().await;
            return Err(error);
        }
        // A settings change may still be on its way to the listener.
        let saved = self.manager.load_settings(self.settings.writer.id).await;
        if !saved.is_ok_and(|it| it.is_same_place(&self.settings)) {
            opened.session.close().await;
            return Err(ConnectionError::ClosedWhileOpening);
        }
        Ok(opened)
    }

    async fn pair(&self, opened: &mut Opened, reader: &Connection) -> Result<(), ConnectionError> {
        let session = match self.endpoint(reader).await {
            Ok(other) => {
                opened.reader_lease = other.lease;
                Ok(other.session)
            }
            Err(error) if unavailable(&error) => {
                if self
                    .settings
                    .writer
                    .target
                    .reader
                    .as_ref()
                    .is_some_and(|it| it.fallback)
                {
                    return Ok(());
                }
                Err(EngineError::Unreachable {
                    host: "the reader".to_owned(),
                })
            }
            Err(error) => return Err(error),
        };
        opened.session = Arc::new(Routed::new(Arc::clone(&opened.session), session));
        Ok(())
    }

    async fn endpoint(&self, connection: &Connection) -> Result<Opened, ConnectionError> {
        let connector = &self.manager.connector;
        let report = |step| self.manager.slots.report(self.id, step);
        let profiles = aws_profiles(connection);
        report(first_step(connection));
        let engine = connector.engine_for(connection)?;
        let default_database = engine.descriptor().databases.default_on(connection);
        let credentials = connector
            .credentials
            .find(connection, Password::Saved)
            .await?;
        for profile in profiles {
            connector.check_aws(profile).await?;
        }
        if connection.route.kind() != RouteKind::Direct {
            report(Step::Tunnel);
        }
        let lease = self.manager.tunnels.lease(connection).await?;
        report(Step::SignIn);
        let request = SignInTo {
            engine,
            connection: connection.clone(),
            dial: lease.as_ref().map(|lease| lease.tunnel.local_address()),
            credentials,
        };
        let session = request.connect().await?;
        Ok(Opened {
            session,
            default_database,
            lease,
            reader_lease: None,
        })
    }

    async fn keep(self, opened: Opened) -> Result<Arc<OwnedSession>, ConnectionError> {
        let clock = Arc::clone(&self.manager.log.clock);
        let session = Arc::new(OwnedSession {
            key: self.id.key,
            session: opened.session,
            read_only: self.settings.writer.read_only,
            writer: std::sync::OnceLock::new(),
            default_database: opened.default_database,
            usage: Arc::new(Usage::new((clock, self.manager.slots.tabs(self.id)))),
            log: self.manager.log.clone(),
        });
        if self.manager.slots.open(self.id, &session).is_err() {
            self.manager.close(session.session.as_ref()).await;
            return Err(ConnectionError::ClosedWhileOpening);
        }
        let keeper = Keeper {
            manager: Arc::clone(&self.manager),
            id: self.id,
            settings: self.settings,
            session: Arc::clone(&session),
            lease: opened.lease,
            reader_lease: opened.reader_lease,
        };
        self.manager.work.spawn(keeper.run());
        Ok(session)
    }
}

fn unavailable(error: &ConnectionError) -> bool {
    match error {
        ConnectionError::Engine(
            EngineError::Unreachable { .. } | EngineError::Lost | EngineError::TimedOut(_),
        ) => true,
        ConnectionError::Tunnel(error) => matches!(
            **error,
            TunnelError::Unreachable { .. } | TunnelError::TimedOut(_) | TunnelError::SessionEnded
        ),
        ConnectionError::Store(_)
        | ConnectionError::UnknownEngine(_)
        | ConnectionError::Settings(_)
        | ConnectionError::NoPassword(_)
        | ConnectionError::Secrets(_)
        | ConnectionError::Aws(_)
        | ConnectionError::Engine(_)
        | ConnectionError::ClosedWhileOpening => false,
    }
}

fn first_step(connection: &Connection) -> Step {
    match (aws_profiles(connection).len(), connection.route.kind()) {
        (1.., _) => Step::AwsSession,
        (0, RouteKind::Ssh | RouteKind::AwsSsm) => Step::Tunnel,
        (0, RouteKind::Direct) => Step::SignIn,
    }
}

/// Everyone who waited may leave before the attempt is over.
struct AbandonOnDrop {
    manager: Arc<SessionManager>,
    id: AttemptId,
}

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        self.manager.slots.abandon(self.id);
    }
}

impl SessionManager {
    /// Joins what the owner has open or is opening, or starts anew.
    pub(super) fn claim(self: &Arc<Self>, wanted: Wanted) -> Claim {
        let settings = wanted.settings.clone();
        self.slots.claim(wanted, |id| {
            let stop = self.quit.child_token();
            let opening = Opening {
                manager: Arc::clone(self),
                id,
                settings,
                stop: stop.clone(),
            };
            Begun {
                attempt: opening.begin(),
                stop,
            }
        })
    }

    pub(super) async fn load_settings(
        &self,
        id: ConnectionId,
    ) -> Result<Settings, ConnectionError> {
        let (writer, saved_reader) = self.saved.load_pair(id).await?;
        let Some(reader) = &writer.target.reader else {
            return Ok(Settings {
                writer,
                reader: None,
            });
        };
        let engine = self.connector.engine_for(&writer)?;
        if engine.descriptor().routing != Routing::Replica {
            return Err(SpecError::ConflictingOption("reader".to_owned()).into());
        }
        let connection = match &reader.source {
            ReaderSource::Address(address) => writer.at_reader(address),
            ReaderSource::Saved(_) => saved_reader
                .filter(|reader| writer.can_pair_with(reader))
                .ok_or_else(|| SpecError::ConflictingOption("reader".to_owned()))?,
        };
        Ok(Settings {
            writer,
            reader: Some(Arc::new(connection)),
        })
    }

    /// Resolves once the saved connection leads somewhere else, or can no longer be used.
    pub(super) async fn settings_replaced(&self, current: &Settings) {
        let mut changes = self.store.changes();
        while self.is_current(current).await {
            connections_changed(&mut changes).await;
        }
    }

    /// The app has no time for this when it quits. The server notices when the socket closes.
    pub(super) async fn close(&self, session: &dyn Session) {
        tokio::select! {
            biased;
            () = self.quit.cancelled() => {}
            () = session.close() => {}
        }
    }

    async fn is_current(&self, settings: &Settings) -> bool {
        self.load_settings(settings.writer.id)
            .await
            .is_ok_and(|saved| saved.matches(settings))
    }
}

async fn connections_changed(changes: &mut Receiver<Area>) {
    // Having missed some changes means this one may be among them.
    while !matches!(
        changes.recv().await,
        Ok(Area::Connections) | Err(RecvError::Lagged(_))
    ) {}
}
