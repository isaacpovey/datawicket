use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use tempfile::TempDir;
use testcontainers::{ContainerAsync, GenericImage, ImageExt, runners::AsyncRunner};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    time::{sleep, timeout},
};

use super::server::{MONGO_PORT, Server};

/// Where sshd listens, inside the network it shares with the database.
pub const PORT: u16 = 2222;

const MEMORY_BYTES: i64 = 96 * 1024 * 1024;
const CPU_NANOS: i64 = 500_000_000;

const START: &str = r#"
umask 077
mkdir -p /root/.ssh
echo "$AUTHORIZED_KEY" > /root/.ssh/authorized_keys
echo "$HOST_KEY" > /tmp/host_key
exec /usr/sbin/sshd -D -p 2222 -h /tmp/host_key -o AllowTcpForwarding=yes
"#;

/// An SSH server that shares the loopback address of a database, and a forward through it.
pub struct Bastion {
    _container: ContainerAsync<GenericImage>,
    _files: TempDir,
    ssh: Child,
    pub local_address: SocketAddr,
}

impl Bastion {
    pub async fn in_front_of(server: &Server) -> Self {
        let files = TempDir::new().unwrap();
        let user_key = generate_key(&files.path().join("user"));
        let host_key = generate_key(&files.path().join("host"));
        let network = format!("container:{}", server.id());
        let container = GenericImage::new("testcontainers/sshd", "1.3.0")
            .with_env_var("AUTHORIZED_KEY", read(&public(&user_key)))
            .with_env_var("HOST_KEY", read(&host_key))
            .with_cmd([START])
            .with_network(network)
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = server.port(PORT).await;
        timeout(Duration::from_secs(60), wait_for_greeting(port))
            .await
            .unwrap();
        let known_hosts = files.path().join("known_hosts");
        let known = format!("[127.0.0.1]:{port} {}", read(&public(&host_key)));
        std::fs::write(&known_hosts, known).unwrap();
        let local_address = free_address();
        Self {
            _container: container,
            ssh: forward(&Forward {
                port,
                user_key,
                known_hosts,
                local_address,
            }),
            _files: files,
            local_address,
        }
    }
}

impl Drop for Bastion {
    fn drop(&mut self) {
        self.ssh.kill().unwrap();
        self.ssh.wait().unwrap();
    }
}

struct Forward {
    port: u16,
    user_key: PathBuf,
    known_hosts: PathBuf,
    local_address: SocketAddr,
}

/// Uses nothing of the user's own: no config, agent, keys or known hosts.
fn forward(forward: &Forward) -> Child {
    let known_hosts = forward.known_hosts.display();
    Command::new("ssh")
        .args(["-F", "none", "-N", "-p", &forward.port.to_string()])
        .arg("-L")
        .arg(format!("{}:127.0.0.1:{MONGO_PORT}", forward.local_address))
        .arg("-i")
        .arg(&forward.user_key)
        .args(["-o", "BatchMode=yes"])
        .args(["-o", "ExitOnForwardFailure=yes"])
        .args(["-o", "GlobalKnownHostsFile=/dev/null"])
        .args(["-o", "IdentitiesOnly=yes"])
        .args(["-o", "IdentityAgent=none"])
        .args(["-o", "StrictHostKeyChecking=yes"])
        .args(["-o", &format!("UserKnownHostsFile={known_hosts}")])
        .arg("root@127.0.0.1")
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn generate_key(path: &Path) -> PathBuf {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
    path.to_owned()
}

fn public(key: &Path) -> PathBuf {
    key.with_extension("pub")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn free_address() -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap()
}

/// The port answers before sshd does, because Docker listens on it.
async fn wait_for_greeting(port: u16) {
    while !greets(port).await {
        sleep(Duration::from_millis(100)).await;
    }
}

async fn greets(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await else {
        return false;
    };
    let mut greeting = [0; 4];
    stream.read_exact(&mut greeting).await.is_ok() && &greeting == b"SSH-"
}
