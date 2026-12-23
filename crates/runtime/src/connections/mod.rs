//! Turns saved connections into sessions, for the person and for agents.

mod clock;
mod connector;
mod credentials;
mod error;
mod form_test;
mod gate;
mod keeper;
mod opening;
mod registry;
mod run;
mod session;
mod slots;
mod state;
#[cfg(test)]
mod tests;
mod tunnels;
mod usage;

use std::sync::Arc;

use datawicket_aws::AwsProfiles;
use datawicket_core::engine::Session;
use datawicket_secrets::Secrets;
use datawicket_store::{Connections as SavedConnections, History, Store};
use datawicket_tunnel::Tunnels;
use tokio::sync::watch;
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
    opening::Parts,
    run::RunLog,
    slots::{Claim, Slots},
    state::Ending,
    tunnels::{SharedTunnels, TunnelSource},
};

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
    parts: Arc<Parts>,
}

/// Keeps the session open while there are unsaved edits.
#[must_use = "dropping it says the edit is over"]
pub struct OpenEdit {
    parts: Arc<Parts>,
    key: SessionKey,
}

impl Connections {
    pub fn new(setup: ConnectionSetup) -> Self {
        let tunnels: Arc<Tunnels> = Arc::clone(&setup.tunnels);
        Self::through(tunnels, setup)
    }

    fn through(tunnels: Arc<dyn TunnelSource>, setup: ConnectionSetup) -> Self {
        let parts = Parts {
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
            },
            store: setup.store,
            work: TaskTracker::new(),
            quit: CancellationToken::new(),
        };
        Self {
            parts: Arc::new(parts),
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
        loop {
            // Every time, so that a session never outlives the settings it was opened with.
            let connection = match self.parts.saved.load(key.connection).await {
                Ok(connection) => connection,
                Err(error) => {
                    let error = ConnectionError::from(error);
                    self.parts.slots.end(key, (&error).into());
                    return Err(error);
                }
            };
            match self.parts.claim(key, connection) {
                Claim::Open(session) => return Ok(session),
                Claim::Opening(attempt) => {
                    let session = attempt.await?;
                    return Ok(session);
                }
                Claim::Unchecked(session) => match session.server().await {
                    Ok(_) => return Ok(session),
                    Err(_) => session.usage.end(Ending::Lost),
                },
            }
        }
    }

    /// Cancels what runs in it. Does nothing when it is not open.
    pub fn close(&self, key: SessionKey) {
        self.parts.slots.end(key, ConnectionState::Closed);
    }

    pub fn state(&self, key: SessionKey) -> watch::Receiver<ConnectionState> {
        self.parts.slots.state(key)
    }

    pub fn start_edit(&self, key: SessionKey) -> OpenEdit {
        self.parts.slots.start_edit(key);
        OpenEdit {
            parts: Arc::clone(&self.parts),
            key,
        }
    }

    /// Tries unsaved settings and leaves nothing open.
    pub async fn test(&self, test: ConnectionTest) -> Result<(), ConnectionError> {
        let testing = self
            .parts
            .work
            .track_future(form_test::run(&self.parts, test));
        tokio::select! {
            biased;
            () = self.parts.quit.cancelled() => Err(ConnectionError::ClosedWhileOpening),
            tested = testing => tested,
        }
    }

    /// Ends every session and resolves once every tunnel is gone. Call it before the app exits,
    /// or the programs behind the tunnels stay. Nothing can be opened afterwards.
    pub async fn shut_down(&self) {
        self.parts.quit.cancel();
        self.parts.work.close();
        self.parts.work.wait().await;
    }
}

impl Drop for OpenEdit {
    fn drop(&mut self) {
        self.parts.slots.finish_edit(self.key);
    }
}
