use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
};

use async_trait::async_trait;
use datawicket_core::connection::{Connection, ConnectionId, HostPort, Route};
use datawicket_core::engine::SpecError;
use datawicket_tunnel::{OpenTunnel, Tunnel, TunnelError, Tunnels};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};

use super::ConnectionError;

/// Where tunnels come from. A trait so tests can cut one without a server.
#[async_trait]
pub(super) trait TunnelSource: Send + Sync {
    async fn open(&self, request: OpenTunnel)
    -> Result<Option<Arc<dyn OpenedTunnel>>, TunnelError>;
}

#[async_trait]
pub(super) trait OpenedTunnel: Send + Sync {
    fn local_address(&self) -> SocketAddr;

    async fn closed(&self);
}

#[async_trait]
impl TunnelSource for Tunnels {
    async fn open(
        &self,
        request: OpenTunnel,
    ) -> Result<Option<Arc<dyn OpenedTunnel>>, TunnelError> {
        let tunnel = Self::open(self, request).await?;
        Ok(tunnel.map(|tunnel| -> Arc<dyn OpenedTunnel> { Arc::new(tunnel) }))
    }
}

#[async_trait]
impl OpenedTunnel for Tunnel {
    fn local_address(&self) -> SocketAddr {
        Self::local_address(self)
    }

    async fn closed(&self) {
        Self::closed(self).await;
    }
}

type Opened = Result<Option<Arc<dyn OpenedTunnel>>, Arc<TunnelError>>;
type Opening = BoxFuture<'static, Opened>;

/// A writer with an extra address and its reader have the same saved id.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Endpoint {
    Writer(ConnectionId),
    Single(ConnectionId),
}

/// One tunnel per endpoint, for everyone who uses it. It closes when the last lease is dropped.
pub(super) struct SharedTunnels {
    source: Arc<dyn TunnelSource>,
    leases: Mutex<HashMap<Endpoint, Leased>>,
}

struct Leased {
    spec: TunnelSpec,
    opening: Option<WeakShared<Opening>>,
}

#[derive(Clone, PartialEq, Eq)]
struct TunnelSpec {
    route: Route,
    target: HostPort,
}

pub(super) struct TunnelLease {
    pub tunnel: Arc<dyn OpenedTunnel>,
    /// Lets others find the tunnel for as long as it is in use.
    _shared: Shared<Opening>,
}

impl SharedTunnels {
    pub(super) fn new(source: Arc<dyn TunnelSource>) -> Self {
        Self {
            source,
            leases: Mutex::default(),
        }
    }

    /// `None` when the route needs no tunnel.
    pub(super) async fn lease(
        &self,
        connection: &Connection,
    ) -> Result<Option<TunnelLease>, ConnectionError> {
        let Some(spec) = spec_for(connection)? else {
            return Ok(None);
        };
        let endpoint = match connection.target.reader {
            Some(_) => Endpoint::Writer(connection.id),
            None => Endpoint::Single(connection.id),
        };
        let shared = self.join(endpoint, spec);
        let opened = shared.clone().await.map_err(ConnectionError::Tunnel)?;
        Ok(opened.map(|tunnel| TunnelLease {
            tunnel,
            _shared: shared,
        }))
    }

    /// Opens a tunnel nobody else gets.
    pub(super) async fn open_own(
        &self,
        connection: &Connection,
    ) -> Result<Option<Arc<dyn OpenedTunnel>>, ConnectionError> {
        match spec_for(connection)? {
            Some(TunnelSpec { route, target }) => {
                Ok(self.source.open(OpenTunnel { route, target }).await?)
            }
            None => Ok(None),
        }
    }

    fn join(&self, connection: Endpoint, spec: TunnelSpec) -> Shared<Opening> {
        // Nothing in here can be left half changed by a panic.
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        let usable = leases
            .get(&connection)
            .filter(|leased| leased.spec == spec)
            .and_then(|leased| leased.opening.as_ref()?.upgrade())
            .filter(is_usable);
        usable.unwrap_or_else(|| {
            let opening = self.begin(spec.clone());
            let leased = Leased {
                spec,
                opening: opening.downgrade(),
            };
            leases.insert(connection, leased);
            opening
        })
    }

    fn begin(&self, TunnelSpec { route, target }: TunnelSpec) -> Shared<Opening> {
        let source = Arc::clone(&self.source);
        async move { Ok(source.open(OpenTunnel { route, target }).await?) }
            .boxed()
            .shared()
    }
}

fn spec_for(connection: &Connection) -> Result<Option<TunnelSpec>, ConnectionError> {
    match (&connection.route, connection.target.hosts.as_slice()) {
        (Route::Direct, _) => Ok(None),
        (route, [target]) => Ok(Some(TunnelSpec {
            route: route.clone(),
            target: target.clone(),
        })),
        (route, _) => Err(SpecError::Route(route.kind()).into()),
    }
}

/// Still opening, or open with its link up.
fn is_usable(opening: &Shared<Opening>) -> bool {
    match opening.peek() {
        None => true,
        Some(Ok(tunnel)) => tunnel
            .as_ref()
            .is_none_or(|tunnel| tunnel.closed().now_or_never().is_none()),
        Some(Err(_)) => false,
    }
}
