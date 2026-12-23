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
    ConnectionError, SessionKey, Step,
    connector::{Connector, SignInTo, aws_profiles},
    credentials::Password,
    keeper::Keeper,
    run::RunLog,
    session::OwnedSession,
    slots::{Attempt, Claim, Place, Slots, Wanted, is_same_session},
    tunnels::{SharedTunnels, TunnelLease},
    usage::Usage,
};

/// What it takes to open a session and to look after it.
pub(super) struct Parts {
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
    lease: Option<TunnelLease>,
}

pub(super) struct Opening {
    pub parts: Arc<Parts>,
    pub place: Place,
    pub connection: Connection,
    pub stop: CancellationToken,
}

impl Opening {
    pub(super) fn begin(self) -> Attempt {
        let work = self.parts.work.clone();
        work.track_future(self.run()).boxed().shared()
    }

    async fn run(self) -> Result<Arc<OwnedSession>, ConnectionError> {
        let _place = AbandonOnDrop {
            parts: Arc::clone(&self.parts),
            place: self.place,
        };
        let opened = tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(ConnectionError::ClosedWhileOpening),
            () = self.parts.settings_replaced(&self.connection) => {
                Err(ConnectionError::ClosedWhileOpening)
            }
            opened = self.connect() => opened,
        };
        match opened {
            Ok(opened) => self.keep(opened).await,
            Err(error) => {
                self.parts.slots.leave(self.place, (&error).into());
                Err(error)
            }
        }
    }

    async fn connect(&self) -> Result<Opened, ConnectionError> {
        let connection = &self.connection;
        let connector = &self.parts.connector;
        let report = |step| self.parts.slots.report(self.place, step);
        let profiles = aws_profiles(connection);
        report(first_step(connection));
        let engine = connector.engine_for(connection)?;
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
        let lease = self.parts.tunnels.lease(connection).await?;
        report(Step::SignIn);
        let request = SignInTo {
            engine,
            connection: connection.clone(),
            dial: lease.as_ref().map(|lease| lease.tunnel.local_address()),
            credentials,
        };
        Ok(Opened {
            session: request.connect().await?,
            lease,
        })
    }

    async fn keep(&self, opened: Opened) -> Result<Arc<OwnedSession>, ConnectionError> {
        let session = Arc::new(OwnedSession {
            key: self.place.key,
            session: opened.session,
            usage: Arc::new(Usage::new(Arc::clone(&self.parts.log.clock))),
            log: self.parts.log.clone(),
        });
        if self.parts.slots.open(self.place, &session).is_err() {
            session.session.close().await;
            return Err(ConnectionError::ClosedWhileOpening);
        }
        let keeper = Keeper {
            parts: Arc::clone(&self.parts),
            place: self.place,
            connection: self.connection.clone(),
            session: Arc::clone(&session),
            lease: opened.lease,
        };
        self.parts.work.spawn(keeper.run());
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
    parts: Arc<Parts>,
    place: Place,
}

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        self.parts.slots.abandon(self.place);
    }
}

impl Parts {
    /// Joins what the owner has open or is opening, or starts anew.
    pub(super) fn claim(self: &Arc<Self>, key: SessionKey, connection: Connection) -> Claim {
        let stop = self.quit.child_token();
        let wanted = Wanted {
            key,
            connection: connection.clone(),
            stop: stop.clone(),
        };
        self.slots.claim(wanted, |place| {
            Opening {
                parts: Arc::clone(self),
                place,
                connection,
                stop,
            }
            .begin()
        })
    }

    /// Resolves once the saved connection leads somewhere else, or can no longer be used.
    pub(super) async fn settings_replaced(&self, current: &Connection) {
        let mut changes = self.store.changes();
        while let Ok(saved) = self.saved.load(current.id).await
            && is_same_session(&saved, current)
        {
            connections_changed(&mut changes).await;
        }
    }
}

async fn connections_changed(changes: &mut Receiver<Area>) {
    // Having missed some changes means this one may be among them.
    while !matches!(
        changes.recv().await,
        Ok(Area::Connections) | Err(RecvError::Lagged(_))
    ) {}
}
