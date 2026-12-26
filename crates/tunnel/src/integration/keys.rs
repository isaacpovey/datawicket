use std::{
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};

use russh::keys::{agent::client::AgentClient, load_secret_key};
use tempfile::TempDir;
use tokio::{
    process::Child,
    time::{sleep, timeout},
};

/// A key pair on disk, made by OpenSSH.
pub struct KeyFile {
    _folder: TempDir,
    pub path: PathBuf,
}

impl KeyFile {
    pub fn generate(kind: &str) -> Self {
        Self::generate_protected(kind, "")
    }

    pub fn generate_protected(kind: &str, passphrase: &str) -> Self {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("key");
        ssh_keygen(&["-q", "-t", kind, "-N", passphrase, "-C", ""], &path);
        Self {
            _folder: folder,
            path,
        }
    }

    pub fn private(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }

    pub fn public(&self) -> String {
        std::fs::read_to_string(self.path.with_extension("pub")).unwrap()
    }

    pub fn fingerprint(&self) -> String {
        let shown = ssh_keygen(&["-l"], &self.path).stdout;
        let shown = String::from_utf8(shown).unwrap();
        shown.split(' ').nth(1).unwrap().to_owned()
    }
}

pub fn ssh_keygen(arguments: &[&str], file: &Path) -> Output {
    let output = Command::new("ssh-keygen")
        .args(arguments)
        .arg("-f")
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    output
}

/// An `ssh-agent` of the test's own, reached only through its socket path.
pub struct Agent {
    _process: Child,
    _folder: TempDir,
    pub socket: PathBuf,
}

impl Agent {
    pub async fn holding(keys: &[&KeyFile]) -> Self {
        let folder = TempDir::new().unwrap();
        let socket = folder.path().join("agent");
        let process = tokio::process::Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // The socket is there a moment before the agent listens on it.
        let connected = async {
            loop {
                match AgentClient::connect_uds(&socket).await {
                    Ok(client) => break client,
                    Err(_) => sleep(Duration::from_millis(10)).await,
                }
            }
        };
        let mut client = timeout(Duration::from_secs(10), connected).await.unwrap();
        for key in keys {
            let key = load_secret_key(&key.path, None).unwrap();
            client.add_identity(&key, &[]).await.unwrap();
        }
        Self {
            _process: process,
            _folder: folder,
            socket,
        }
    }
}
