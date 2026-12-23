// Ported from dbflux crates/dbflux_ssm/src/process.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

mod process_group;
#[cfg(test)]
mod tests;

use std::{
    ffi::{OsStr, OsString},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use datawicket_core::connection::HostPort;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, copy, sink},
    net::TcpStream,
    process::{ChildStderr, Command},
    time::{sleep, timeout},
};
use tokio_util::task::AbortOnDropHandle;

use self::process_group::{ProcessGroup, free_address};
use crate::TunnelError;

const READY_CHECK: Duration = Duration::from_millis(200);
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// What `aws` prints when signing in again would help.
const EXPIRED: [&str; 6] = [
    "expiredtoken",
    "token has expired",
    "session has expired",
    "session associated with this profile has expired",
    "error loading sso token",
    "session token not found or invalid",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsTools {
    pub aws: PathBuf,
    pub session_manager_plugin: PathBuf,
}

pub struct OpenSsm<'a> {
    pub tools: &'a AwsTools,
    pub instance: String,
    pub profile: String,
    pub region: String,
    pub target: HostPort,
}

pub struct SsmTunnel {
    address: SocketAddr,
    processes: ProcessGroup,
    _output: AbortOnDropHandle<Vec<u8>>,
}

impl SsmTunnel {
    pub async fn open(request: OpenSsm<'_>) -> Result<Self, TunnelError> {
        request.tools.check()?;
        let address = free_address().map_err(TunnelError::LocalSocket)?;
        let (processes, stderr) =
            ProcessGroup::spawn(request.command(address.port())).map_err(TunnelError::Command)?;
        let output = AbortOnDropHandle::new(tokio::spawn(read_output(stderr)));
        tokio::select! {
            biased;
            exited = processes.exited() => {
                exited.map_err(TunnelError::Command)?;
                // Stops whatever still holds the other end of the output.
                drop(processes);
                Err(why_it_ended(output, request.profile).await)
            }
            ready = plugin_listens(&processes, address) => {
                ready?;
                Ok(Self { address, processes, _output: output })
            }
        }
    }

    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    pub async fn closed(&self) {
        // A process we can no longer watch is as good as gone.
        self.processes.exited().await.ok();
    }
}

impl AwsTools {
    fn check(&self) -> Result<(), TunnelError> {
        [
            ("aws", &self.aws),
            ("session-manager-plugin", &self.session_manager_plugin),
        ]
        .into_iter()
        .find(|(_, path)| !path.is_file())
        .map_or(Ok(()), |(name, _)| Err(TunnelError::MissingTool(name)))
    }
}

impl OpenSsm<'_> {
    fn command(&self, local_port: u16) -> Command {
        let parameters = json!({
            "host": [self.target.host],
            "portNumber": [self.target.port.to_string()],
            "localPortNumber": [local_port.to_string()],
        });
        let mut command = Command::new(&self.tools.aws);
        // `--name=value` keeps a value that starts with `-` from becoming an option.
        // `--profile` beats keys in the environment, `AWS_PROFILE` does not.
        command
            .args(["ssm", "start-session"])
            .arg("--document-name=AWS-StartPortForwardingSessionToRemoteHost")
            .arg(format!("--target={}", self.instance))
            .arg(format!("--parameters={parameters}"))
            .arg(format!("--profile={}", self.profile))
            .arg(format!("--region={}", self.region))
            .env("PATH", path_with(&self.tools.session_manager_plugin))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command
    }
}

/// `aws` looks the plugin up in `PATH`, which is short for apps opened from Finder.
fn path_with(plugin: &Path) -> OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let folder = plugin.parent().unwrap_or(plugin).as_os_str();
    [folder, &inherited].join(OsStr::new(":"))
}

async fn plugin_listens(processes: &ProcessGroup, address: SocketAddr) -> Result<(), TunnelError> {
    accepts(address).await;
    match processes.listens_on(address).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(TunnelError::PortTaken),
        Err(error) => Err(TunnelError::PortCheck(error)),
    }
}

async fn accepts(address: SocketAddr) {
    while !connects(address).await {
        sleep(READY_CHECK).await;
    }
}

/// A connection to a free port can be given that same port as its own and
/// reach itself, which says nothing about the plugin.
async fn connects(address: SocketAddr) -> bool {
    match TcpStream::connect(address).await {
        Ok(stream) => stream.local_addr().is_ok_and(|own| own != address),
        Err(_) => false,
    }
}

/// Keeps the start and reads the rest too, because `aws` stops when nobody does.
async fn read_output(mut stderr: ChildStderr) -> Vec<u8> {
    let mut start = Vec::new();
    let mut limited = (&mut stderr).take(MAX_OUTPUT_BYTES);
    // An unreadable pipe leaves less to recognise, nothing more.
    limited.read_to_end(&mut start).await.ok();
    copy(&mut stderr, &mut sink()).await.ok();
    start
}

/// The output itself is never shown or logged: it can hold tokens.
async fn why_it_ended(output: AbortOnDropHandle<Vec<u8>>, profile: String) -> TunnelError {
    match timeout(LAST_OUTPUT, output).await {
        Ok(Ok(output)) if says_expired(&output) => TunnelError::AwsSessionExpired { profile },
        _ => TunnelError::SessionEnded,
    }
}

fn says_expired(output: &[u8]) -> bool {
    let output = String::from_utf8_lossy(output).to_lowercase();
    EXPIRED.iter().any(|message| output.contains(message))
}
