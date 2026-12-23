use std::{path::Path, process::Command, time::Duration};

use datawicket_core::connection::{HostPort, Route};
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ExecCommand, IntoContainerPort},
    runners::AsyncRunner,
};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    time::{sleep, timeout},
};

pub const USER: &str = "shop";
pub const PASSWORD: &str = "correct horse battery";

const LOCALHOST: &str = "127.0.0.1";
const POSTGRES_PORT: u16 = 5432;
const SSH_PORT: u16 = 2222;
const POSTGRES_MEMORY_BYTES: i64 = 256 * 1024 * 1024;
const SSH_MEMORY_BYTES: i64 = 96 * 1024 * 1024;
const CPU_NANOS: i64 = 500_000_000;
const SOON: Duration = Duration::from_secs(60);

const START_SSH: &str = r#"
umask 077
mkdir -p /root/.ssh
echo "$AUTHORIZED_KEY" > /root/.ssh/authorized_keys
echo "$HOST_KEY" > /tmp/host_key
exec /usr/sbin/sshd -D -p 2222 -h /tmp/host_key -o AllowTcpForwarding=yes
"#;

/// Postgres on a loopback address that is only reachable through an SSH server.
pub struct Server {
    postgres: ContainerAsync<GenericImage>,
    ssh: ContainerAsync<GenericImage>,
    /// A home folder with an SSH key and the server's host key.
    pub home: TempDir,
    ssh_port: u16,
}

impl Server {
    pub async fn start(version: &str) -> Self {
        let home = TempDir::new().unwrap();
        let folder = home.path().join(".ssh");
        std::fs::create_dir(&folder).unwrap();
        let postgres = start_postgres(version).await;
        let network = format!("container:{}", postgres.id());
        let ssh = GenericImage::new("testcontainers/sshd", "1.3.0")
            .with_env_var("AUTHORIZED_KEY", generate_key(&folder, "user").public)
            .with_env_var("HOST_KEY", generate_key(&folder, "host").private)
            .with_cmd([START_SSH])
            .with_network(network)
            .with_host_config_modifier(|host| {
                host.memory = Some(SSH_MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let ssh_port = postgres.get_host_port_ipv4(SSH_PORT).await.unwrap();
        timeout(SOON, wait_for_greeting(ssh_port)).await.unwrap();
        let host_key = std::fs::read_to_string(folder.join("host.pub")).unwrap();
        let known = format!("[{LOCALHOST}]:{ssh_port} {host_key}");
        std::fs::write(folder.join("known_hosts"), known).unwrap();
        let server = Self {
            postgres,
            ssh,
            home,
            ssh_port,
        };
        timeout(SOON, server.wait_for_postgres()).await.unwrap();
        server
    }

    pub fn route(&self) -> Route {
        Route::Ssh {
            host: LOCALHOST.to_owned(),
            port: self.ssh_port,
            user: "root".to_owned(),
            key: Some(self.home.path().join(".ssh/user")),
        }
    }

    /// As the SSH server sees it.
    pub fn database(&self) -> HostPort {
        HostPort {
            host: LOCALHOST.to_owned(),
            port: POSTGRES_PORT,
        }
    }

    /// Leaves the server itself running, so clients can come back.
    pub async fn cut_off_ssh_clients(&self) {
        assert!(run(&self.ssh, "pkill -f '^sshd-session'").await);
    }

    pub async fn has_no_ssh_clients(&self) {
        while !run(&self.ssh, "! pgrep -f '^sshd-session'").await {
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn wait_for_postgres(&self) {
        // The server that runs the init scripts does not listen on TCP.
        let ready = format!("pg_isready -h {LOCALHOST} -U {USER}");
        while !run(&self.postgres, &ready).await {
            sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn start_postgres(version: &str) -> ContainerAsync<GenericImage> {
    GenericImage::new("postgres", version)
        .with_exposed_port(SSH_PORT.tcp())
        .with_env_var("POSTGRES_USER", USER)
        .with_env_var("POSTGRES_PASSWORD", PASSWORD)
        // Without this, whoever comes from the loopback address needs no password.
        .with_env_var("POSTGRES_INITDB_ARGS", "--auth-host=scram-sha-256")
        .with_cmd(["postgres", "-c", "listen_addresses=127.0.0.1"])
        .with_host_config_modifier(|host| {
            host.memory = Some(POSTGRES_MEMORY_BYTES);
            host.nano_cpus = Some(CPU_NANOS);
        })
        .start()
        .await
        .unwrap()
}

struct KeyPair {
    private: String,
    public: String,
}

fn generate_key(folder: &Path, name: &str) -> KeyPair {
    let path = folder.join(name);
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    KeyPair {
        private: std::fs::read_to_string(&path).unwrap(),
        public: std::fs::read_to_string(path.with_extension("pub")).unwrap(),
    }
}

/// Whether the script succeeds. Its output does not arrive on every Docker.
async fn run(container: &ContainerAsync<GenericImage>, script: &str) -> bool {
    let command = ExecCommand::new(["sh", "-c", script]);
    let result = container.exec(command).await.unwrap();
    loop {
        match result.exit_code().await.unwrap() {
            Some(code) => return code == 0,
            None => sleep(Duration::from_millis(20)).await,
        }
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
