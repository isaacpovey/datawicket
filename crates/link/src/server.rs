use std::{io, path::Path, time::Duration};

use datawicket_core::agent::Caller;
use tokio::{
    net::{UnixListener, UnixStream},
    task::spawn_blocking,
    time::timeout,
};

use crate::{
    error::{IdentityError, LinkError},
    identity::{BRIDGE_NAME, Peer, TrustedBridge, own_team},
    places::{Place, Places},
    platform::macos::AuditToken,
    socket::{listen, socket_folder},
    stream::{AgentStream, StreamParts},
};

const LONGEST_IDENTIFICATION: Duration = Duration::from_secs(5);

/// Listens for `datawicket-mcp`, the bridge that agents start.
#[derive(Debug)]
pub struct LinkServer {
    listener: UnixListener,
    trusted: TrustedBridge,
    places: Places,
}

/// Lets tests use a socket and a bridge of their own.
#[cfg(debug_assertions)]
#[derive(Debug)]
pub struct DevelopmentLink<'a> {
    pub folder: &'a Path,
    pub trusted: TrustedBridge,
}

impl LinkServer {
    /// Call this inside the Tokio runtime.
    pub fn bind() -> Result<Self, LinkError> {
        Self::listen_in(&socket_folder()?, own_bridge()?)
    }

    #[cfg(debug_assertions)]
    pub fn bind_for_development(link: DevelopmentLink<'_>) -> Result<Self, LinkError> {
        Self::listen_in(link.folder, link.trusted)
    }

    fn listen_in(folder: &Path, trusted: TrustedBridge) -> Result<Self, LinkError> {
        Ok(Self {
            listener: UnixListener::from_std(listen(folder)?)?,
            trusted,
            places: Places::new(),
        })
    }

    /// Hangs up on callers that are over the limit or already gone.
    pub async fn accept(&self) -> io::Result<NewConnection> {
        loop {
            let (socket, _) = self.listener.accept().await?;
            if let (Some(place), Ok(process)) = (self.places.take(), AuditToken::of_peer(&socket)) {
                return Ok(NewConnection {
                    socket,
                    place,
                    peer: Peer {
                        process,
                        trusted: self.trusted.clone(),
                    },
                });
            }
        }
    }
}

/// Built from source without a certificate, a debug build has no signature to compare.
fn own_bridge() -> Result<TrustedBridge, LinkError> {
    if cfg!(debug_assertions) {
        let app = std::env::current_exe()?;
        return Ok(TrustedBridge::AtPath(app.with_file_name(BRIDGE_NAME)));
    }
    own_team()?
        .map(|team| TrustedBridge::SignedBy { team })
        .ok_or(LinkError::UnsignedApp)
}

/// A caller that has not been identified. Nothing it sent has been read.
pub struct NewConnection {
    socket: UnixStream,
    place: Place,
    peer: Peer,
}

#[derive(Debug)]
pub struct AgentConnection {
    pub caller: Caller,
    pub stream: AgentStream,
}

impl NewConnection {
    /// Hangs up when it fails.
    pub async fn identify(self) -> Result<AgentConnection, IdentityError> {
        let Self {
            socket,
            place,
            peer,
        } = self;
        // The place goes along, so checks that got stuck still count towards the limit.
        let identifying = spawn_blocking(move || peer.identify().map(|agent| (agent, place)));
        let (agent, place) = timeout(LONGEST_IDENTIFICATION, identifying)
            .await
            .or(Err(IdentityError::TookTooLong))???;
        let place = place.of(&agent.caller.identity);
        let place = place.ok_or(IdentityError::TooManyConnections)?;
        Ok(AgentConnection {
            caller: agent.caller,
            stream: AgentStream::new(StreamParts {
                socket,
                watch: agent.watch,
                place,
            })?,
        })
    }
}
