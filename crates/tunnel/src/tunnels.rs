use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use datawicket_core::connection::{HostPort, Route};
use tokio::{task::spawn_blocking, time::timeout};

use crate::{
    TunnelError,
    ssh::{
        Destination, HostKey, KnownHosts, OpenSsh, Plan, Planner, SshConfig, SshKeys, SshTunnel,
        UnlockKey,
    },
    ssm::{AwsTools, OpenSsm, SsmTunnel},
};

const READY_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSettings {
    /// Holds `.ssh/config` and `.ssh/known_hosts`.
    pub home: PathBuf,
    /// Who to sign in as when neither the route nor the SSH config says.
    pub local_user: String,
    pub ssh_agent: Option<PathBuf>,
    pub aws_tools: AwsTools,
}

/// Made once per app run. It remembers the passphrases of SSH keys.
pub struct Tunnels {
    settings: TunnelSettings,
    known_hosts: Arc<KnownHosts>,
    keys: SshKeys,
}

pub struct OpenTunnel {
    /// For SSH, an empty user or port 0 means "use the SSH config".
    pub route: Route,
    /// As seen from the last host on the route.
    pub target: HostPort,
}

/// Forwards `local_address` to the target until it is dropped.
pub struct Tunnel(Link);

enum Link {
    Ssh(SshTunnel),
    Ssm(SsmTunnel),
}

impl Tunnels {
    pub fn new(settings: TunnelSettings) -> Self {
        Self {
            known_hosts: Arc::new(KnownHosts::new(settings.home.join(".ssh/known_hosts"))),
            keys: SshKeys::new(settings.ssh_agent.clone()),
            settings,
        }
    }

    /// `None` when the route needs no tunnel.
    pub async fn open(&self, request: OpenTunnel) -> Result<Option<Tunnel>, TunnelError> {
        let OpenTunnel { route, target } = request;
        let opening = async {
            match route {
                Route::Direct => Ok(None),
                Route::Ssh {
                    host,
                    port,
                    user,
                    key,
                } => {
                    let destination = Destination {
                        host,
                        user: Some(user).filter(|user| !user.is_empty()),
                        port: Some(port).filter(|port| *port != 0),
                        key,
                    };
                    self.open_ssh(destination, target).await.map(Some)
                }
                Route::AwsSsm {
                    instance,
                    profile,
                    region,
                } => {
                    let request = OpenSsm {
                        tools: &self.settings.aws_tools,
                        instance,
                        profile,
                        region,
                        target,
                    };
                    let tunnel = SsmTunnel::open(request).await?;
                    Ok(Some(Tunnel(Link::Ssm(tunnel))))
                }
            }
        };
        timeout(READY_LIMIT, opening)
            .await
            .unwrap_or(Err(TunnelError::TimedOut(READY_LIMIT)))
    }

    /// Adds a key the person accepted to `known_hosts`. Refused if the host
    /// has a different key there by now.
    pub async fn trust_host(&self, key: HostKey) -> Result<(), TunnelError> {
        let known_hosts = Arc::clone(&self.known_hosts);
        spawn_blocking(move || known_hosts.trust(key)).await?
    }

    /// Checks the passphrase and keeps it until the app quits.
    pub async fn unlock_key(&self, request: UnlockKey) -> Result<(), TunnelError> {
        self.keys.unlock(request).await
    }

    async fn open_ssh(&self, to: Destination, target: HostPort) -> Result<Tunnel, TunnelError> {
        let request = OpenSsh {
            plan: self.plan(to).await?,
            keys: &self.keys,
            target,
        };
        Ok(Tunnel(Link::Ssh(SshTunnel::open(request).await?)))
    }

    async fn plan(&self, to: Destination) -> Result<Plan, TunnelError> {
        let known_hosts = Arc::clone(&self.known_hosts);
        let config = SshConfig {
            home: self.settings.home.clone(),
            local_user: self.settings.local_user.clone(),
        };
        spawn_blocking(move || {
            let planner = Planner {
                config: &config,
                known_hosts: &known_hosts,
            };
            planner.plan(to)
        })
        .await?
    }
}

impl Tunnel {
    pub fn local_address(&self) -> SocketAddr {
        match &self.0 {
            Link::Ssh(tunnel) => tunnel.local_address(),
            Link::Ssm(tunnel) => tunnel.local_address(),
        }
    }

    /// Resolves when the link drops. The local port then no longer works.
    pub async fn closed(&self) {
        match &self.0 {
            Link::Ssh(tunnel) => tunnel.closed().await,
            Link::Ssm(tunnel) => tunnel.closed().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_direct_route_needs_no_tunnel() {
        let tunnels = Tunnels::new(TunnelSettings {
            home: PathBuf::new(),
            local_user: String::new(),
            ssh_agent: None,
            aws_tools: AwsTools {
                aws: PathBuf::new(),
                session_manager_plugin: PathBuf::new(),
            },
        });
        let request = OpenTunnel {
            route: Route::Direct,
            target: HostPort {
                host: "db.shop.example".to_owned(),
                port: 5432,
            },
        };

        assert!(tunnels.open(request).await.unwrap().is_none());
    }
}
