//! Turns saved connections into sessions, for the person and for agents.

mod clock;
mod connector;
mod credentials;
mod data_change;
mod error;
mod form_test;
mod gate;
mod keeper;
mod opening;
mod registry;
mod routing;
mod run;
mod session;
mod slots;
mod state;
mod tabs;
#[cfg(test)]
pub(crate) mod tests;
mod tunnels;
mod usage;

use std::sync::Arc;

use datawicket_aws::AwsProfiles;
use datawicket_core::{
    connection::{ConnectionId, TabId},
    engine::Session,
};
use datawicket_secrets::Secrets;
use datawicket_store::{Connections as SavedConnections, History, Store};
use datawicket_tunnel::Tunnels;
use tokio::sync::{broadcast, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub use self::{
    clock::{Clock, SystemClock},
    error::ConnectionError,
    form_test::{ConnectionTest, PassedStep},
    gate::ConsoleGate,
    registry::EngineRegistry,
    state::{ConnectionState, Owner, SessionKey, Step},
};
use self::{
    connector::Connector,
    credentials::CredentialSources,
    data_change::CHANGES_KEPT,
    opening::SessionManager,
    run::RunLog,
    slots::{Claim, Slots, Wanted},
    tunnels::{SharedTunnels, TunnelSource},
};
pub use opening::Settings;

pub struct ConnectionSetup {
    pub engines: EngineRegistry,
    pub store: Store,
    pub secrets: Arc<dyn Secrets>,
    pub aws: AwsProfiles,
    pub tunnels: Arc<Tunnels>,
    pub clock: Arc<dyn Clock>,
}

/// Made once per app run. Everything here has to be awaited on Tokio.
#[derive(Clone)]
pub struct Connections {
    manager: Arc<SessionManager>,
}

/// Keeps the session open while there are unsaved edits.
#[must_use = "dropping it says the edit is over"]
pub struct OpenEdit {
    manager: Arc<SessionManager>,
    key: SessionKey,
}

impl Connections {
    pub fn new(setup: ConnectionSetup) -> Self {
        let tunnels: Arc<Tunnels> = Arc::clone(&setup.tunnels);
        Self::through(tunnels, setup)
    }

    fn through(tunnels: Arc<dyn TunnelSource>, setup: ConnectionSetup) -> Self {
        let work = TaskTracker::new();
        let quit = CancellationToken::new();
        let manager = SessionManager {
            saved: SavedConnections::new(setup.store.clone()),
            connector: Connector {
                engines: setup.engines,
                credentials: CredentialSources {
                    secrets: setup.secrets,
                    aws: setup.aws,
                },
            },
            tunnels: SharedTunnels::new(tunnels),
            slots: Slots::default(),
            log: RunLog {
                history: History::new(setup.store.clone()),
                clock: setup.clock,
                work: work.clone(),
                quit: quit.clone(),
                data_changes: broadcast::Sender::new(CHANGES_KEPT),
            },
            store: setup.store,
            work,
            quit,
        };
        Self {
            manager: Arc::new(manager),
        }
    }

    /// Call this before every use instead of keeping the session. It returns the open one at once,
    /// or connects a single time. A session that ended answers [`EngineError::Lost`] for good.
    ///
    /// Everyone who asks for the same key at once gets the outcome of one attempt. Dropping the
    /// future only cancels the attempt when nobody else waits for it.
    ///
    /// [`EngineError::Lost`]: datawicket_core::engine::EngineError::Lost
    pub async fn open(&self, key: SessionKey) -> Result<Arc<dyn Session>, ConnectionError> {
        let (session, _) = self.open_with_settings(key).await?;
        Ok(session)
    }

    /// Share the tab's existing session and history, changing only the destination of reads.
    pub async fn open_writer(&self, key: SessionKey) -> Result<Arc<dyn Session>, ConnectionError> {
        let (session, _) = self.open_writer_with_settings(key).await?;
        Ok(session)
    }

    pub async fn open_writer_with_settings(
        &self,
        key: SessionKey,
    ) -> Result<(Arc<dyn Session>, Settings), ConnectionError> {
        let (owned, settings) = self.open_owned(key).await?;
        Ok((owned.on_writer(), settings))
    }

    /// Also gives what the connection was when it was opened.
    pub async fn open_with_settings(
        &self,
        key: SessionKey,
    ) -> Result<(Arc<dyn Session>, Settings), ConnectionError> {
        let (session, connection) = self.open_owned(key).await?;
        Ok((session, connection))
    }

    async fn open_owned(
        &self,
        key: SessionKey,
    ) -> Result<(Arc<session::OwnedSession>, Settings), ConnectionError> {
        let asked = self.manager.slots.ask(key);
        loop {
            // Every time, so that a session never outlives the settings it was opened with.
            let settings = match self.manager.load_settings(key.connection).await {
                Ok(connection) => connection,
                Err(error) => {
                    self.manager.slots.end(asked, (&error).into());
                    return Err(error);
                }
            };
            let wanted = Wanted {
                asked,
                settings: settings.clone(),
            };
            match self.manager.claim(wanted) {
                Claim::Open(session) => return Ok((session, settings)),
                Claim::Opening(attempt) => {
                    let session = attempt.await?;
                    return Ok((session, settings));
                }
                Claim::Unchecked(session) => session.check().await,
                Claim::Closed => return Err(ConnectionError::ClosedWhileOpening),
            }
        }
    }

    /// For work that nobody asked for: `None` instead of connecting.
    pub async fn already_open(
        &self,
        key: SessionKey,
    ) -> Result<Option<Arc<dyn Session>>, ConnectionError> {
        loop {
            let settings = self.manager.load_settings(key.connection).await?;
            match self.manager.slots.find_open(key, &settings) {
                Some(Claim::Open(session)) => return Ok(Some(session)),
                Some(Claim::Unchecked(session)) => session.check().await,
                Some(Claim::Opening(_) | Claim::Closed) | None => return Ok(None),
            }
        }
    }

    /// Names a connection each time an operation that may change data starts or ends on it, whoever
    /// runs it. Edits of rows count too, and changes from outside the app do not.
    pub fn data_changes(&self) -> broadcast::Receiver<ConnectionId> {
        self.manager.log.data_changes.subscribe()
    }

    /// Whether closing the tab, or ending its session, may roll back a transaction. Also true when
    /// that has happened and nobody was told.
    pub fn may_have_a_transaction(&self, (key, tab): (SessionKey, TabId)) -> bool {
        self.manager.slots.marks(key).has(tab)
    }

    /// For whoever shows a person that the tab's server connection is gone. Until then, every run
    /// and question of a tab that may have had a transaction there fails with
    /// [`EngineError::Reconnected`]. Gives back whether this was such a tab.
    ///
    /// [`EngineError::Reconnected`]: datawicket_core::engine::EngineError::Reconnected
    pub fn was_told(&self, tab: (SessionKey, TabId)) -> bool {
        self.manager.slots.was_told(tab)
    }

    /// Cancels what runs in it. Does nothing when it is not open.
    pub fn close(&self, key: SessionKey) {
        self.manager.slots.close(key);
    }

    pub fn state(&self, key: SessionKey) -> watch::Receiver<ConnectionState> {
        self.manager.slots.state(key)
    }

    pub fn start_edit(&self, key: SessionKey) -> OpenEdit {
        self.manager.slots.start_edit(key);
        OpenEdit {
            manager: Arc::clone(&self.manager),
            key,
        }
    }

    /// Tries unsaved settings and leaves nothing open.
    pub async fn test(&self, test: ConnectionTest) -> Result<(), ConnectionError> {
        let testing = self
            .manager
            .work
            .track_future(form_test::run(&self.manager, test));
        tokio::select! {
            biased;
            () = self.manager.quit.cancelled() => Err(ConnectionError::ClosedWhileOpening),
            tested = testing => tested,
        }
    }

    /// Ends every session, writes down what was running as lost without asking the server, and
    /// resolves once every tunnel is gone. Call it before the app exits, or the programs behind
    /// the tunnels stay. Nothing can be opened afterwards.
    pub async fn shut_down(&self) {
        self.manager.quit.cancel();
        self.manager.work.close();
        self.manager.work.wait().await;
    }
}

impl Drop for OpenEdit {
    fn drop(&mut self) {
        self.manager.slots.finish_edit(self.key);
    }
}
