use std::{
    ffi::OsStr,
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use datawicket_link::{
    AgentConnection, DevelopmentLink, IdentityError, LinkServer, NewConnection, TrustedBridge,
};
use tempfile::TempDir;
use tokio::time::timeout;

pub const BRIDGE: &str = env!("CARGO_BIN_EXE_datawicket-mcp");
pub const LONGEST_WAIT: Duration = Duration::from_secs(20);

/// Stands in for the app: it listens in a folder of its own.
pub struct App {
    folder: TempDir,
    server: LinkServer,
}

impl App {
    pub fn start() -> Self {
        Self::trusting(TrustedBridge::AtPath(BRIDGE.into()))
    }

    pub fn trusting(trusted: TrustedBridge) -> Self {
        let folder = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let server = LinkServer::bind_for_development(DevelopmentLink {
            folder: folder.path(),
            trusted,
        })
        .unwrap();
        Self { folder, server }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    pub fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, content).unwrap();
        path
    }

    /// Runs with its input and output held open by the test, and stops when dropped.
    pub fn run<const N: usize>(
        &self,
        program: impl AsRef<OsStr>,
        arguments: [&OsStr; N],
    ) -> Running {
        Running(
            Command::new(program)
                .args(arguments)
                .env("DATAWICKET_DEV_LINK_FOLDER", self.folder.path())
                .env("BRIDGE", BRIDGE)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    /// Runs a script that starts the bridge.
    pub fn run_perl(&self, script: &Path) -> Running {
        self.run("/usr/bin/perl", [script.as_os_str()])
    }

    pub async fn accept(&self) -> NewConnection {
        timeout(LONGEST_WAIT, self.server.accept())
            .await
            .unwrap()
            .unwrap()
    }

    pub async fn identify_next(&self) -> Result<AgentConnection, IdentityError> {
        self.accept().await.identify().await
    }
}

pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}
