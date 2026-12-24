use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, ConnectionId, Environment},
    engine::{Engine, Language},
};
use datawicket_runtime::{Connections, EngineRegistry};
use datawicket_store::{Area, Checked, Connections as ConnectionStore, Store, StoreError};
use datawicket_ui::{ConnectionFace, Logo};
use gpui::{Context, Entity, SharedString, Task};
use tokio::sync::{broadcast::error::RecvError, mpsc};

use crate::{
    alert::{self, Afterwards},
    bridge::Bridge,
    console::Workers,
    error::AppError,
};

/// What views need from outside their window.
#[derive(Clone)]
pub struct Services {
    pub bridge: Bridge,
    pub connections: Connections,
    pub workers: Workers,
    pub saved: ConnectionStore,
    pub known: Entity<KnownConnections>,
}

/// A saved connection that can be opened.
#[derive(Clone)]
pub struct KnownConnection {
    pub id: ConnectionId,
    pub environment: Environment,
    pub face: ConnectionFace,
    pub engine: Arc<dyn Engine>,
    pub saved: Connection,
}

/// The saved connections, in the order they are listed. Follows every change to them.
pub struct KnownConnections {
    pub all: Vec<KnownConnection>,
    _changes: Task<()>,
}

/// Reads the connections that can be opened. One that was changed outside the app cannot, and
/// neither can one for a database type this version does not have.
#[derive(Clone)]
pub struct ConnectionList {
    pub store: Store,
    pub engines: EngineRegistry,
}

impl ConnectionList {
    pub async fn load(&self) -> Result<Vec<KnownConnection>, StoreError> {
        let tree = ConnectionStore::new(self.store.clone()).load_tree().await?;
        Ok(tree
            .connections
            .into_iter()
            .filter_map(|connection| match connection {
                Checked::Trusted(connection) => self.known(connection),
                Checked::Tampered(_) => None,
            })
            .collect())
    }

    fn known(&self, connection: Connection) -> Option<KnownConnection> {
        let engine = self.engines.find(&connection.engine)?;
        Some(KnownConnection {
            id: connection.id,
            environment: connection.environment,
            face: ConnectionFace {
                logo: Logo::try_from(engine.descriptor().logo).ok()?,
                name: SharedString::from(connection.name.clone()),
                environment: connection.environment,
            },
            engine: Arc::clone(engine),
            saved: connection,
        })
    }

    async fn send_changes(self, sender: mpsc::Sender<Result<Vec<KnownConnection>, StoreError>>) {
        let mut changes = self.store.changes();
        loop {
            match changes.recv().await {
                Ok(Area::Connections) | Err(RecvError::Lagged(_)) => {}
                Ok(_) => continue,
                Err(RecvError::Closed) => return,
            }
            if sender.send(self.load().await).await.is_err() {
                return;
            }
        }
    }
}

impl KnownConnections {
    pub fn new(
        loaded: Vec<KnownConnection>,
        (list, bridge): (ConnectionList, &Bridge),
        cx: &Context<Self>,
    ) -> Self {
        let mut changes = bridge.stream(|sender| list.send_changes(sender));
        let follow = cx.spawn(async move |known, cx| {
            loop {
                let error = match changes.next().await {
                    Ok(Some(Ok(loaded))) => match known.update(cx, |it, cx| it.replace(loaded, cx))
                    {
                        Ok(()) => continue,
                        Err(_) => return,
                    },
                    Ok(None) => return,
                    Ok(Some(Err(error))) => AppError::Store(error),
                    Err(panic) => AppError::BackgroundWork(panic),
                };
                cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
            }
        });
        Self {
            all: loaded,
            _changes: follow,
        }
    }

    fn replace(&mut self, loaded: Vec<KnownConnection>, cx: &mut Context<Self>) {
        self.all = loaded;
        cx.notify();
    }

    pub fn find(&self, id: ConnectionId) -> Option<&KnownConnection> {
        self.all.iter().find(|connection| connection.id == id)
    }

    pub fn using(&self, language: Language) -> impl Iterator<Item = &KnownConnection> {
        self.all
            .iter()
            .filter(move |connection| connection.engine.descriptor().language == language)
    }
}
