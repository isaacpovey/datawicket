use std::{cell::RefCell, path::PathBuf, pin::Pin, rc::Rc, sync::Arc};

use datawicket_aws::{AwsError, AwsProfiles};
use datawicket_core::connection::{Connection, ConnectionId};
use datawicket_runtime::{Broker, ConnectionSettings, Connections, EngineRegistry};
use datawicket_store::{Area, Checked, Connections as ConnectionStore, Store, StoreError};
use datawicket_tunnel::Tunnels;
use datawicket_ui::{ConnectionFace, Logo};
use gpui::{App, Context, Entity, SharedString, Task};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{
    agents::{Asking, Guide, KnownAgents, Reachable},
    alert::{self, Afterwards},
    approvals::Waiting,
    bridge::Bridge,
    complete::SuggestedNames,
    console::Workers,
    error::AppError,
    palette::KnownNames,
    saved::KnownQueries,
    saved_tree::SavedTree,
    sidebar::SavedConnections,
    store_changes::{SavedPart, follow},
    updates::AskGitHub,
};

pub use crate::saved_tree::KnownConnection;

/// Signs in to an AWS profile, in the browser.
pub type SignInToAws =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), AwsError>> + Send>> + Send + Sync>;

/// What views need from outside their window.
#[derive(Clone)]
pub struct Services {
    pub bridge: Bridge,
    pub store: Store,
    pub connections: Connections,
    pub workers: Workers,
    /// Decides whether what an agent asks for runs.
    pub broker: Broker,
    pub agents: Entity<KnownAgents>,
    pub asking: Entity<Asking>,
    pub guide: Entity<Guide>,
    pub reachable: Reachable,
    /// What agents want to do, for the person to answer.
    pub waiting: Entity<Waiting>,
    pub known: Entity<KnownConnections>,
    pub names: Entity<KnownNames>,
    pub suggested: Entity<SuggestedNames>,
    pub queries: Entity<KnownQueries>,
    pub engines: EngineRegistry,
    pub saved: SavedConnections,
    /// The ones `connections` uses, so that a host trusted here is trusted there.
    pub tunnels: Arc<Tunnels>,
    pub aws: AwsProfiles,
    pub sign_in_to_aws: SignInToAws,
    pub ask_github: AskGitHub,
    /// What `~` stands for.
    pub home: PathBuf,
    pub last_change: LastChange,
    /// Held by the notice that is open, for one at a time.
    pub notices: Arc<Mutex<()>>,
}

/// Cancelled once the last change that was asked for is made.
#[derive(Clone, Default)]
pub struct LastChange(Rc<RefCell<Option<CancellationToken>>>);

impl LastChange {
    pub fn is_made(&self) -> bool {
        let last = self.0.borrow();
        last.as_ref().is_none_or(CancellationToken::is_cancelled)
    }
}

impl Services {
    /// Changes what is saved, after every change that was asked for before. Shows an error when
    /// that fails. Quitting waits for it.
    pub fn change(
        &self,
        work: impl Future<Output = Result<(), AppError>> + Send + 'static,
        cx: &App,
    ) {
        self.change_or((work, |_| {}), cx);
    }

    /// Also does something else when it fails.
    pub fn change_or(
        &self,
        (work, when_failed): (
            impl Future<Output = Result<(), AppError>> + Send + 'static,
            impl FnOnce(&mut App) + 'static,
        ),
        cx: &App,
    ) {
        let made = CancellationToken::new();
        let before = self.last_change.0.replace(Some(made.clone()));
        // Also when the work fails, panics or never starts.
        let made = made.drop_guard();
        let changing = self.bridge.run(self.saved.track(async move {
            let _made = made;
            if let Some(before) = before {
                before.cancelled().await;
            }
            work.await
        }));
        cx.spawn(async move |cx| {
            let changed = changing.await.map_err(AppError::BackgroundWork).flatten();
            let Err(error) = changed else {
                return;
            };
            cx.update(|cx| {
                when_failed(cx);
                alert::show(error, Afterwards::KeepRunning, cx);
            });
        })
        .detach();
    }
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
}

impl KnownConnections {
    pub fn new(
        loaded: SavedTree,
        (list, bridge): (ConnectionList, &Bridge),
        cx: &Context<Self>,
    ) -> Self {
        let store = list.store.clone();
        let saved = SavedPart {
            areas: &[Area::Connections],
            load: move || {
                let list = list.clone();
                async move { list.load().await }
            },
            failed: AppError::Store,
        };
        Self {
            tree: loaded,
            _changes: follow(saved, Self::replace, (&store, bridge, cx)),
        }
    }

    fn replace(&mut self, loaded: SavedTree, cx: &mut Context<Self>) {
        self.tree = loaded;
        cx.notify();
    }

    pub fn find(&self, id: ConnectionId) -> Option<&KnownConnection> {
        self.tree.connection(id)
    }

    pub fn settings(&self, id: ConnectionId) -> Option<ConnectionSettings> {
        self.find(id).map(|known| self.tree.settings(&known.saved))
    }

    pub fn all(&self) -> &[KnownConnection] {
        &self.tree.connections
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Mutex, time::Duration};

    use gpui::TestAppContext;

    use super::*;
    use crate::test_world::World;

    #[gpui::test]
    fn changes_are_made_in_the_order_they_were_asked_for(cx: &mut TestAppContext) {
        let world = World::new(&[]);
        let services = world.services(cx);
        let made = Arc::new(Mutex::new(vec![]));
        let slow_and_fails = (Duration::from_millis(20), Err(AppError::NoHomeFolder));
        let quick = (Duration::ZERO, Ok(()));
        for (number, (takes, outcome)) in [slow_and_fails, quick].into_iter().enumerate() {
            let made = Arc::clone(&made);
            let work = async move {
                tokio::time::sleep(takes).await;
                made.lock().unwrap().push(number);
                outcome
            };
            cx.update(|cx| services.change(work, cx));
        }
        world.block_on(services.saved.finish());
        assert_eq!(*made.lock().unwrap(), [0, 1]);
    }
}
