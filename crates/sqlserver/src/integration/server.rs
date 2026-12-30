use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Weak},
    time::Duration,
};

use datawicket_core::connection::Tls;
use rcgen::{CertificateParams, KeyPair};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::{
    runtime::Runtime,
    sync::Mutex,
    time::{sleep, timeout},
};
use uuid::Uuid;

use super::console::{Console, as_admin};
use crate::url::DEFAULT_PORT;

/// Owns the database of its test, and has no rights outside it.
pub const USER: &str = "shop";
pub const PASSWORD: &str = "Correct horse/battery 9";
/// The name on the server's certificate.
pub const LOCAL_NAME: &str = "localhost";

const MEMORY_BYTES: i64 = 2_560 * 1024 * 1024;
const MEMORY_FOR_ROWS_MB: &str = "1536";

const START_WITH_TLS: &str = r#"
mkdir -p /var/opt/mssql
echo "$CERTIFICATE" > /var/opt/mssql/server.crt
echo "$KEY" > /var/opt/mssql/server.key
chmod 600 /var/opt/mssql/server.key
cat > /var/opt/mssql/mssql.conf <<END
[network]
tlscert = /var/opt/mssql/server.crt
tlskey = /var/opt/mssql/server.key
tlsprotocols = 1.2
END
exec /opt/mssql/bin/sqlservr
"#;

/// A server takes too much memory for each test to have one. Outlives the runtime of the test
/// that started it.
static DOCKER: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().unwrap());
static MACHINES: LazyLock<Mutex<HashMap<String, Weak<Machine>>>> = LazyLock::new(Mutex::default);

/// One for each version, for as long as a test needs it.
struct Machine {
    container: Option<ContainerAsync<GenericImage>>,
    port: u16,
    certificate: PathBuf,
}

/// A database of its own for one test.
pub struct Server {
    machine: Arc<Machine>,
    pub database: String,
}

impl Server {
    pub async fn start(version: &str) -> Self {
        let machine = Machine::shared(version).await;
        let server = Self {
            machine,
            database: format!("shop_{}", Uuid::now_v7().simple()),
        };
        let database = &server.database;
        Console::connect(as_admin(&server, "master"))
            .await
            .unwrap()
            .setup(&format!(
                "create database {database};
                 alter authorization on database::{database} to {USER}"
            ))
            .await;
        server
    }

    pub fn port(&self) -> u16 {
        self.machine.port
    }

    /// Only this certificate.
    pub fn trusted(&self) -> Tls {
        Tls::Verified {
            root_certificate: Some(self.machine.certificate.clone()),
        }
    }
}

impl Machine {
    async fn shared(version: &str) -> Arc<Self> {
        let mut machines = MACHINES.lock().await;
        if let Some(running) = machines.get(version).and_then(Weak::upgrade) {
            return running;
        }
        let image = version.to_owned();
        let started = DOCKER.spawn(async move { Self::start(&image).await });
        let machine = Arc::new(started.await.unwrap());
        machines.insert(version.to_owned(), Arc::downgrade(&machine));
        machine
    }

    async fn start(version: &str) -> Self {
        let key = KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
        let certificate = CertificateParams::new([LOCAL_NAME.to_owned()]).unwrap();
        let certificate = certificate.self_signed(&key).unwrap().pem();
        let container = GenericImage::new("mcr.microsoft.com/mssql/server", version)
            .with_exposed_port(DEFAULT_PORT.tcp())
            .with_platform("linux/amd64")
            .with_env_var("ACCEPT_EULA", "Y")
            .with_env_var("MSSQL_SA_PASSWORD", PASSWORD)
            .with_env_var("MSSQL_MEMORY_LIMIT_MB", MEMORY_FOR_ROWS_MB)
            .with_env_var("CERTIFICATE", certificate.clone())
            .with_env_var("KEY", key.serialize_pem())
            .with_cmd(["/bin/bash", "-c", START_WITH_TLS])
            .with_host_config_modifier(|host| host.memory = Some(MEMORY_BYTES))
            .with_startup_timeout(Duration::from_secs(300))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(DEFAULT_PORT).await.unwrap();
        let path = std::env::temp_dir().join(format!("{}.crt", Uuid::now_v7()));
        std::fs::write(&path, certificate).unwrap();
        let machine = Self {
            container: Some(container),
            port,
            certificate: path,
        };
        machine.prepare().await;
        machine
    }

    async fn prepare(&self) {
        let ready = async {
            loop {
                match Console::connect(as_admin(self.port, "master")).await {
                    Ok(console) => return console,
                    Err(_) => sleep(Duration::from_millis(200)).await,
                }
            }
        };
        let console = timeout(Duration::from_secs(120), ready).await.unwrap();
        let login = format!("create login {USER} with password = '{PASSWORD}', check_policy = off");
        console.setup(&login).await;
    }
}

impl From<&Server> for u16 {
    fn from(server: &Server) -> Self {
        server.port()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        std::fs::remove_file(&self.certificate).unwrap();
        let container = self.container.take();
        let (removed, wait) = std::sync::mpsc::channel();
        DOCKER.spawn(async move {
            if let Some(container) = container {
                container.rm().await.unwrap();
            }
            removed.send(()).unwrap();
        });
        wait.recv().unwrap();
    }
}
