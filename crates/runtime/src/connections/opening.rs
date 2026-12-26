use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, RouteKind},
    engine::Session,
};
use datawicket_store::{Area, Connections as SavedConnections, Store};
use futures_util::FutureExt;
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::{
    ConnectionError, Step,
    connector::{Connector, SignInTo, aws_profiles},
    credentials::Password,
    keeper::Keeper,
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

struct Opened {
    session: Arc<dyn Session>,
    default_database: Option<String>,
    lease: Option<TunnelLease>,
}

pub(super) struct Opening {
    pub manager: Arc<SessionManager>,
    pub id: AttemptId,
    pub connection: Connection,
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
            () = self.manager.settings_replaced(&self.connection) => {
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
        let connection = &self.connection;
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
        // The news of a change may still be on its way.
        if !self.manager.is_current(connection).await {
            session.close().await;
            return Err(ConnectionError::ClosedWhileOpening);
        }
        Ok(Opened {
            session,
            default_database,
            lease,
        })
    }

    async fn keep(&self, opened: Opened) -> Result<Arc<OwnedSession>, ConnectionError> {
        let clock = Arc::clone(&self.manager.log.clock);
        let session = Arc::new(OwnedSession {
            key: self.id.key,
            session: opened.session,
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
            connection: self.connection.clone(),
            session: Arc::clone(&session),
            lease: opened.lease,
        };
        self.manager.work.spawn(keeper.run());
        Ok(session)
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
        let connection = wanted.connection.clone();
        self.slots.claim(wanted, |id| {
            let stop = self.quit.child_token();
            let opening = Opening {
                manager: Arc::clone(self),
                id,
                connection,
                stop: stop.clone(),
            };
            Begun {
                attempt: opening.begin(),
                stop,
            }
        })
    }

    /// Resolves once the saved connection leads somewhere else, or can no longer be used.
    pub(super) async fn settings_replaced(&self, current: &Connection) {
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

    async fn is_current(&self, connection: &Connection) -> bool {
        let saved = self.saved.load(connection.id).await;
        saved.is_ok_and(|saved| is_same_session(&saved, connection))
    }
}

async fn connections_changed(changes: &mut Receiver<Area>) {
    // Having missed some changes means this one may be among them.
    while !matches!(
        changes.recv().await,
        Ok(Area::Connections) | Err(RecvError::Lagged(_))
    ) {}
}
