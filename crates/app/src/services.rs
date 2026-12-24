use std::{path::PathBuf, pin::Pin, sync::Arc};

use datawicket_aws::{AwsError, AwsProfiles};
use datawicket_core::{
    connection::{Connection, ConnectionId},
    engine::Language,
};
use datawicket_runtime::{Connections, EngineRegistry};
use datawicket_store::{Area, Checked, Connections as ConnectionStore, Store, StoreError};
use datawicket_tunnel::Tunnels;
use datawicket_ui::{ConnectionFace, Logo};
use gpui::{Context, Entity, SharedString, Task};
use tokio::sync::{broadcast::error::RecvError, mpsc};

use crate::{
    alert::{self, Afterwards},
    bridge::Bridge,
    console::Workers,
    error::AppError,
    saved_tree::SavedTree,
    sidebar::SavedConnections,
};

pub use crate::saved_tree::KnownConnection;

/// Signs in to an AWS profile, in the browser.
pub type SignInToAws =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), AwsError>> + Send>> + Send + Sync>;

/// What views need from outside their window.
#[derive(Clone)]
pub struct Services {
    pub bridge: Bridge,
    pub connections: Connections,
    pub workers: Workers,
    pub known: Entity<KnownConnections>,
    pub engines: EngineRegistry,
    pub saved: SavedConnections,
    /// The ones `connections` uses, so that a host trusted here is trusted there.
    pub tunnels: Arc<Tunnels>,
    pub aws: AwsProfiles,
    pub sign_in_to_aws: SignInToAws,
    /// What `~` stands for.
    pub home: PathBuf,
}

/// The saved connections. Follows every change to them.
pub struct KnownConnections {
    pub tree: SavedTree,
    _changes: Task<()>,
}

/// Reads what is saved. Leaves out connections for a database type this version does not have.
#[derive(Clone)]
pub struct ConnectionList {
    pub store: Store,
    pub engines: EngineRegistry,
}

impl ConnectionList {
    pub async fn load(&self) -> Result<SavedTree, StoreError> {
        let saved = ConnectionStore::new(self.store.clone()).load_tree().await?;
        let mut tree = SavedTree {
            folders: saved.folders,
            ..SavedTree::default()
        };
        for connection in saved.connections {
            match connection {
                Checked::Trusted(connection) => tree.connections.extend(self.known(connection)),
                Checked::Tampered(id) => tree.changed_outside.push(id),
            }
        }
        Ok(tree)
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

    async fn send_changes(self, sender: mpsc::Sender<Result<SavedTree, StoreError>>) {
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
        loaded: SavedTree,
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
            tree: loaded,
            _changes: follow,
        }
    }

    fn replace(&mut self, loaded: SavedTree, cx: &mut Context<Self>) {
        self.tree = loaded;
        cx.notify();
    }

    pub fn find(&self, id: ConnectionId) -> Option<&KnownConnection> {
        self.tree.connection(id)
    }

    pub fn using(&self, language: Language) -> impl Iterator<Item = &KnownConnection> {
        self.tree
            .connections
            .iter()
            .filter(move |connection| connection.engine.descriptor().language == language)
    }
}
