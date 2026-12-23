use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use datawicket_core::connection::Tls;
use rcgen::{CertificateParams, CertifiedIssuer, KeyPair};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::timeout,
};
use tokio_postgres::NoTls;
use uuid::Uuid;

pub const USER: &str = "shop";
pub const PASSWORD: &str = "correct horse/battery";
/// The names on the server's certificate. The second does not resolve.
pub const LOCAL_NAME: &str = "localhost";
pub const TUNNELLED_NAME: &str = "db.shop.example";

const MEMORY_BYTES: i64 = 256 * 1024 * 1024;
const CPU_NANOS: i64 = 1_000_000_000;
const AT_ONCE: u32 = 4;
static ROOM: Semaphore = Semaphore::const_new(4);

const START_WITH_TLS: &str = r#"
cd /tmp
echo "$CERTIFICATE" > server.crt
echo "$KEY" > server.key
chmod 600 server.key
chown postgres server.key
exec docker-entrypoint.sh postgres \
    -c ssl=on -c ssl_cert_file=/tmp/server.crt -c ssl_key_file=/tmp/server.key
"#;

pub struct Server {
    _container: ContainerAsync<GenericImage>,
    _room: SemaphorePermit<'static>,
    pub port: u16,
    authority: PathBuf,
}

impl Server {
    pub async fn start(version: &str) -> Self {
        Self::start_holding(version, 1).await
    }

    /// With no other server, and so no other test, running.
    pub async fn start_alone(version: &str) -> Self {
        Self::start_holding(version, AT_ONCE).await
    }

    async fn start_holding(version: &str, permits: u32) -> Self {
        let room = ROOM.acquire_many(permits).await.unwrap();
        let certificates = Certificates::generate();
        let container = GenericImage::new("postgres", version)
            .with_exposed_port(5432.tcp())
            .with_env_var("POSTGRES_USER", USER)
            .with_env_var("POSTGRES_PASSWORD", PASSWORD)
            .with_env_var("CERTIFICATE", certificates.server)
            .with_env_var("KEY", certificates.server_key)
            .with_cmd(["bash", "-c", START_WITH_TLS])
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        wait_until_ready(port).await;
        let authority = std::env::temp_dir().join(format!("{}.crt", Uuid::now_v7()));
        std::fs::write(&authority, certificates.authority).unwrap();
        Self {
            _container: container,
            _room: room,
            port,
            authority,
        }
    }

    pub fn address(&self) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, self.port).into()
    }

    pub fn trusted(&self) -> Tls {
        Tls::Verified {
            root_certificate: Some(self.authority.clone()),
        }
    }
}

/// The server that runs the init scripts does not listen on TCP, so whoever answers is ready.
async fn wait_until_ready(port: u16) {
    let mut config = tokio_postgres::Config::new();
    config
        .host("127.0.0.1")
        .port(port)
        .user(USER)
        .password(PASSWORD)
        .connect_timeout(Duration::from_secs(1));
    let ready = async {
        while config.connect(NoTls).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    timeout(Duration::from_secs(60), ready).await.unwrap();
}

impl Drop for Server {
    fn drop(&mut self) {
        std::fs::remove_file(&self.authority).unwrap();
    }
}

struct Certificates {
    authority: String,
    server: String,
    server_key: String,
}

impl Certificates {
    fn generate() -> Self {
        let mut authority = CertificateParams::default();
        authority.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority =
            CertifiedIssuer::self_signed(authority, KeyPair::generate().unwrap()).unwrap();
        let names = [LOCAL_NAME, TUNNELLED_NAME].map(str::to_owned);
        let key = KeyPair::generate().unwrap();
        let server = CertificateParams::new(names)
            .unwrap()
            .signed_by(&key, &authority)
            .unwrap();
        Self {
            authority: authority.pem(),
            server: server.pem(),
            server_key: key.serialize_pem(),
        }
    }
}
