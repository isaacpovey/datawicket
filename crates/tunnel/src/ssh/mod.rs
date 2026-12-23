mod config;
mod forward;
mod known_hosts;
mod pattern;
mod plan;
mod sign_in;
#[cfg(test)]
mod tests;

use std::{
    borrow::Cow,
    net::{Ipv4Addr, Shutdown, SocketAddr},
    os::fd::AsFd,
    sync::Arc,
    time::Duration,
};

use datawicket_core::connection::HostPort;
use russh::{
    Channel, Preferred,
    client::{self, Msg},
    keys::PublicKeyOrCertificate,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
};
use tokio_util::{
    sync::{CancellationToken, DropGuard},
    task::AbortOnDropHandle,
};

pub use self::{
    config::SshConfig,
    known_hosts::{HostKey, KnownHosts},
    plan::{Destination, Hop, Plan, Planner},
    sign_in::{SshKeys, UnlockKey},
};
use self::{forward::Forward, known_hosts::RecordedKeys};
use crate::TunnelError;

const SSH_PORT: u16 = 22;
const KEEPALIVE: Duration = Duration::from_secs(15);
const MISSED_KEEPALIVES: u32 = 3;
/// Far more than the pools of one connection need. More wait their turn.
pub const MAX_CONNECTIONS: usize = 64;

type Session = client::Handle<HostKeyCheck>;

pub struct SshTunnel {
    address: SocketAddr,
    ended: CancellationToken,
    _forward: AbortOnDropHandle<()>,
    /// Each session runs inside the one before it.
    _jumps: Vec<Session>,
    _socket: CloseOnDrop,
}

pub struct OpenSsh<'a> {
    pub plan: Plan,
    pub keys: &'a SshKeys,
    pub target: HostPort,
}

impl SshTunnel {
    pub async fn open(request: OpenSsh<'_>) -> Result<Self, TunnelError> {
        let OpenSsh { plan, keys, target } = request;
        let (stream, socket) = connect(&plan.first).await?;
        let mut last = start_session(stream, &plan.first, keys).await?;
        let mut jumps = Vec::new();
        for hop in &plan.rest {
            let stream = open_channel(&last.session, &hop.address)
                .await?
                .into_stream();
            let next = start_session(stream, hop, keys).await?;
            jumps.push(std::mem::replace(&mut last, next).session);
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(TunnelError::LocalSocket)?;
        let address = listener.local_addr().map_err(TunnelError::LocalSocket)?;
        let forward = Forward {
            listener,
            session: Arc::new(last.session),
            target,
            ended: last.ended.clone(),
        };
        Ok(Self {
            address,
            ended: last.ended,
            _forward: AbortOnDropHandle::new(tokio::spawn(forward.run())),
            _jumps: jumps,
            _socket: socket,
        })
    }

    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    pub async fn closed(&self) {
        self.ended.cancelled().await;
    }
}

struct LiveSession {
    session: Session,
    ended: CancellationToken,
}

/// Ends the sessions running over the socket at once, even while russh is
/// waiting for the server and would not notice that its handle is gone.
struct CloseOnDrop(std::net::TcpStream);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        // Fails only when the socket is already closed.
        self.0.shutdown(Shutdown::Both).ok();
    }
}

async fn connect(hop: &Hop) -> Result<(TcpStream, CloseOnDrop), TunnelError> {
    let HostPort { host, port } = &hop.address;
    let Ok(stream) = TcpStream::connect((host.as_str(), *port)).await else {
        return Err(TunnelError::Unreachable { host: host.clone() });
    };
    stream.set_nodelay(true).map_err(TunnelError::LocalSocket)?;
    let same_socket = stream
        .as_fd()
        .try_clone_to_owned()
        .map_err(TunnelError::LocalSocket)?;
    Ok((stream, CloseOnDrop(same_socket.into())))
}

async fn start_session(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    hop: &Hop,
    keys: &SshKeys,
) -> Result<LiveSession, TunnelError> {
    let ended = CancellationToken::new();
    let check = HostKeyCheck {
        host: hop.address.clone(),
        recorded_name: hop.recorded_name.clone(),
        recorded: hop.recorded.clone(),
        _ended: ended.clone().drop_guard(),
    };
    let config = Arc::new(client_config(&hop.recorded));
    let mut session = client::connect_stream(config, stream, check).await?;
    keys.sign_in(&mut session, hop).await?;
    Ok(LiveSession { session, ended })
}

fn client_config(recorded: &RecordedKeys) -> client::Config {
    let mut config = client::Config::default();
    config.keepalive_interval = Some(KEEPALIVE);
    // Keepalives cannot be sent while a write is stuck. This ends the session then too.
    config.inactivity_timeout = Some(KEEPALIVE * (MISSED_KEEPALIVES + 1));
    config.preferred.key = Cow::Owned(recorded.preferred(&Preferred::DEFAULT.key));
    config
}

async fn open_channel(session: &Session, to: &HostPort) -> Result<Channel<Msg>, TunnelError> {
    let origin = Ipv4Addr::LOCALHOST.to_string();
    let opened = session
        .channel_open_direct_tcpip(&to.host, to.port.into(), origin, 0)
        .await;
    match opened {
        Err(russh::Error::ChannelOpenFailure(_)) => Err(TunnelError::Unreachable {
            host: to.host.clone(),
        }),
        opened => Ok(opened?),
    }
}

/// russh drops this when the session ends, which is what `ended` reports.
struct HostKeyCheck {
    host: HostPort,
    recorded_name: String,
    recorded: RecordedKeys,
    _ended: DropGuard,
}

impl client::Handler for HostKeyCheck {
    type Error = TunnelError;

    async fn check_server_key(
        &mut self,
        shown: &PublicKeyOrCertificate,
    ) -> Result<bool, TunnelError> {
        // We never offer to take certificates.
        let PublicKeyOrCertificate::PublicKey { key, .. } = shown else {
            return Ok(false);
        };
        self.recorded.verify(HostKey {
            host: self.host.clone(),
            recorded_name: self.recorded_name.clone(),
            key: key.clone(),
        })?;
        Ok(true)
    }
}
