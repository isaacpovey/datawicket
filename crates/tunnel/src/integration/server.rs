use std::{path::PathBuf, time::Duration};

use datawicket_core::connection::{HostPort, Route};
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ExecCommand, IntoContainerPort},
    runners::AsyncRunner,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{Semaphore, SemaphorePermit},
    time::{sleep, timeout},
};

use super::keys::KeyFile;
use crate::{AwsTools, OpenTunnel, Tunnel, TunnelError, TunnelSettings, Tunnels};

pub const USER: &str = "root";
pub const LOCALHOST: &str = "127.0.0.1";
/// Inside the container. The second server is only reachable through the first.
pub const FIRST_PORT: u16 = 2222;
pub const SECOND_PORT: u16 = 2223;
pub const ECHO_PORT: u16 = 7000;
pub const ENDLESS_PORT: u16 = 7001;

const MEMORY_BYTES: i64 = 96 * 1024 * 1024;
const CPU_NANOS: i64 = 500_000_000;
static ROOM: Semaphore = Semaphore::const_new(4);

const START: &str = r#"
umask 077
mkdir -p /root/.ssh
echo "$AUTHORIZED_KEY" > /root/.ssh/authorized_keys
echo "$FIRST_HOST_KEY" > /tmp/first
echo "$SECOND_HOST_KEY" > /tmp/second
nc -lk -p 7000 -e cat &
nc -lk -p 7001 -e yes &
/usr/sbin/sshd -p 2223 -h /tmp/second -o ListenAddress=127.0.0.1 -o AllowTcpForwarding=yes
exec /usr/sbin/sshd -D -p 2222 -h /tmp/first -o AllowTcpForwarding=yes
"#;

pub struct Server {
    container: ContainerAsync<GenericImage>,
    _room: SemaphorePermit<'static>,
    pub port: u16,
    pub user_key: KeyFile,
    pub first_host_key: KeyFile,
    pub second_host_key: KeyFile,
}

impl Server {
    pub async fn start() -> Self {
        Self::start_accepting(KeyFile::generate("ed25519")).await
    }

    pub async fn start_accepting(user_key: KeyFile) -> Self {
        let room = ROOM.acquire().await.unwrap();
        let first_host_key = KeyFile::generate("ed25519");
        let second_host_key = KeyFile::generate("ed25519");
        let container = GenericImage::new("testcontainers/sshd", "1.3.0")
            .with_exposed_port(FIRST_PORT.tcp())
            .with_env_var("AUTHORIZED_KEY", user_key.public())
            .with_env_var("FIRST_HOST_KEY", first_host_key.private())
            .with_env_var("SECOND_HOST_KEY", second_host_key.private())
            .with_cmd([START])
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(FIRST_PORT).await.unwrap();
        timeout(Duration::from_secs(60), wait_for_greeting(port))
            .await
            .unwrap();
        Self {
            container,
            _room: room,
            port,
            user_key,
            first_host_key,
            second_host_key,
        }
    }

    /// Whether the script succeeds. Its output does not arrive on every Docker.
    pub async fn run(&self, script: &str) -> bool {
        let result = self
            .container
            .exec(ExecCommand::new(["sh", "-c", script]))
            .await
            .unwrap();
        let ended = async {
            loop {
                match result.exit_code().await.unwrap() {
                    Some(code) => return code == 0,
                    None => sleep(Duration::from_millis(20)).await,
                }
            }
        };
        timeout(Duration::from_secs(10), ended).await.unwrap()
    }

    /// Counts the clients signed in to either server.
    pub async fn has_sessions(&self, expected: usize) -> bool {
        let count = r"$(ps -o args | grep -c '^sshd-session: root \[priv\]')";
        self.run(&format!("test {count} -eq {expected}")).await
    }

    pub fn route(&self, key: Option<&KeyFile>) -> Route {
        Route::Ssh {
            host: LOCALHOST.to_owned(),
            port: self.port,
            user: USER.to_owned(),
            key: key.map(|key| key.path.clone()),
        }
    }

    pub fn known_as(&self, key: &KeyFile) -> String {
        format!("[{LOCALHOST}]:{} {}", self.port, key.public())
    }
}

/// The port answers before the server does, because Docker listens on it.
async fn wait_for_greeting(port: u16) {
    while !greets(port).await {
        sleep(Duration::from_millis(100)).await;
    }
}

async fn greets(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect((LOCALHOST, port)).await else {
        return false;
    };
    let mut greeting = [0; 4];
    stream.read_exact(&mut greeting).await.is_ok() && &greeting == b"SSH-"
}

/// A home folder and tunnels that use nothing outside it.
pub struct Client {
    pub home: TempDir,
    pub tunnels: Tunnels,
}

impl Client {
    pub fn new(known_hosts: &str) -> Self {
        Self::with_agent(known_hosts, None)
    }

    pub fn with_agent(known_hosts: &str, ssh_agent: Option<PathBuf>) -> Self {
        let home = TempDir::new().unwrap();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(home.path().join(".ssh/known_hosts"), known_hosts).unwrap();
        let tunnels = Tunnels::new(TunnelSettings {
            home: home.path().to_owned(),
            local_user: "nobody".to_owned(),
            ssh_agent,
            aws_tools: AwsTools {
                aws: PathBuf::new(),
                session_manager_plugin: PathBuf::new(),
            },
        });
        Self { home, tunnels }
    }

    pub fn known_hosts(&self) -> PathBuf {
        self.home.path().join(".ssh/known_hosts")
    }

    pub fn write_config(&self, config: &str) {
        std::fs::write(self.home.path().join(".ssh/config"), config).unwrap();
    }

    pub async fn open(&self, route: Route) -> Result<Tunnel, TunnelError> {
        self.open_to(route, ECHO_PORT).await
    }

    pub async fn open_to(&self, route: Route, port: u16) -> Result<Tunnel, TunnelError> {
        let target = HostPort {
            host: LOCALHOST.to_owned(),
            port,
        };
        let opened = self.tunnels.open(OpenTunnel { route, target }).await?;
        Ok(opened.unwrap())
    }
}

pub async fn assert_echoes(tunnel: &Tunnel) {
    let mut stream = TcpStream::connect(tunnel.local_address()).await.unwrap();
    stream.write_all(b"hello").await.unwrap();
    let mut reply = [0; 5];
    let read = stream.read_exact(&mut reply);
    timeout(Duration::from_secs(10), read)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&reply, b"hello");
}
