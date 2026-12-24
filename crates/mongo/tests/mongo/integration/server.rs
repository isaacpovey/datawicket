use std::{net::SocketAddr, sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Connection, HostPort, SignIn, Target, Tls},
    engine::{ConnectRequest, Engine, EngineError, Session},
};
use datawicket_mongo::MongoEngine;
use mongodb::{Client, options::ClientOptions};
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ExecCommand, IntoContainerPort},
    runners::AsyncRunner,
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::{sleep, timeout},
};

use crate::{
    certificates::{Certificates, LOCAL_NAME},
    support::{Password, direct, host, request, target},
};

pub const USER: &str = "activity";
pub const PASSWORD: &str = "correct horse/battery@";
pub const MONGO_PORT: u16 = 27017;

const MEMORY_BYTES: i64 = 640 * 1024 * 1024;
const CPU_NANOS: i64 = 1_000_000_000;
/// Keeps what runs at once within what a small machine can hold.
static ROOM: Semaphore = Semaphore::const_new(3);

const START: &str = r#"
echo "$CERTIFICATE$KEY" > /tmp/server.pem
echo "$AUTHORITY" > /tmp/ca.pem
chown mongodb /tmp/server.pem
exec docker-entrypoint.sh mongod --wiredTigerCacheSizeGB 0.25 \
    --tlsMode preferTLS --tlsCertificateKeyFile /tmp/server.pem \
    --tlsCAFile /tmp/ca.pem --tlsAllowConnectionsWithoutCertificates $ARGUMENTS
"#;

const START_SET: &str = r#"
rs.initiate({ _id: "activity", members: [{ _id: 0, host: "127.0.0.1:27017" }] });
while (!db.hello().isWritablePrimary) sleep(100);
"#;

#[derive(Clone, Copy)]
pub enum Access {
    Open,
    Password,
    /// Listens on the container's own loopback address, with no password.
    LocalOnly,
    /// A script can make commands fail.
    FailPoints,
    /// A replica set of one, which has transactions.
    ReplicaSet,
}

pub struct Server {
    container: ContainerAsync<GenericImage>,
    access: Access,
    _room: SemaphorePermit<'static>,
    files: TempDir,
}

impl Server {
    /// The server may still be starting when this returns.
    pub async fn launch(version: &str, access: Access) -> Self {
        let room = ROOM.acquire().await.unwrap();
        let certificates = Certificates::generate();
        let image = GenericImage::new("mongo", version)
            .with_exposed_port(MONGO_PORT.tcp())
            .with_exposed_port(super::bastion::PORT.tcp())
            .with_env_var("CERTIFICATE", certificates.server)
            .with_env_var("KEY", certificates.server_key)
            .with_env_var("AUTHORITY", &certificates.authority)
            .with_cmd(["bash", "-c", START])
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            });
        let image = match access {
            Access::Open => image,
            Access::Password => image
                .with_env_var("MONGO_INITDB_ROOT_USERNAME", USER)
                .with_env_var("MONGO_INITDB_ROOT_PASSWORD", PASSWORD),
            Access::LocalOnly => image.with_env_var("ARGUMENTS", "--bind_ip 127.0.0.1"),
            Access::FailPoints => {
                image.with_env_var("ARGUMENTS", "--setParameter enableTestCommands=1")
            }
            Access::ReplicaSet => image.with_env_var("ARGUMENTS", "--replSet activity"),
        };
        let files = TempDir::new().unwrap();
        std::fs::write(files.path().join("ca.pem"), certificates.authority).unwrap();
        Self {
            container: image.start().await.unwrap(),
            access,
            _room: room,
            files,
        }
    }

    pub async fn start(version: &str, access: Access) -> Self {
        let connection = |server: HostPort| match access {
            Access::Open | Access::LocalOnly | Access::FailPoints => direct(target(vec![server])),
            Access::ReplicaSet => only(server),
            Access::Password => signed_in(server),
        };
        let server = Self::launch(version, access).await;
        ready(connection(server.address().await), None).await;
        if let Access::ReplicaSet = access {
            server.script(START_SET).await;
        }
        server
    }

    pub fn id(&self) -> &str {
        self.container.id()
    }

    pub async fn port(&self, inside: u16) -> u16 {
        self.container.get_host_port_ipv4(inside).await.unwrap()
    }

    pub async fn address(&self) -> HostPort {
        host("127.0.0.1", self.port(MONGO_PORT).await)
    }

    /// The address by the name on the certificate.
    pub async fn named_address(&self) -> HostPort {
        host(LOCAL_NAME, self.port(MONGO_PORT).await)
    }

    pub fn trusted(&self) -> Tls {
        Tls::Verified {
            root_certificate: Some(self.files.path().join("ca.pem")),
        }
    }

    /// Whether the command succeeds. Its output does not arrive on every Docker.
    pub async fn run(&self, command: &[&str]) -> bool {
        let result = self
            .container
            .exec(ExecCommand::new(command.iter().copied()))
            .await
            .unwrap();
        loop {
            match result.exit_code().await.unwrap() {
                Some(code) => return code == 0,
                None => sleep(Duration::from_millis(50)).await,
            }
        }
    }

    /// Runs in mongosh, with every right, on the `activity` database.
    pub async fn script(&self, script: &str) {
        let sign_in: &[&str] = match self.access {
            Access::Open | Access::LocalOnly | Access::FailPoints | Access::ReplicaSet => &[],
            Access::Password => &[
                "-u",
                USER,
                "-p",
                PASSWORD,
                "--authenticationDatabase",
                "admin",
            ],
        };
        let command = ["mongosh", "activity", "--quiet", "--norc", "--eval", script];
        assert!(self.run(&[&command, sign_in].concat()).await);
    }

    /// The documents that `docker compose` starts with.
    pub async fn seed(&self) {
        self.script(include_str!("../../../../../docker/seed/activity.js"))
            .await;
    }

    /// A plain driver client, to look at the server from outside the crate.
    pub async fn driver(&self) -> Client {
        let port = self.port(MONGO_PORT).await;
        let url = format!("mongodb://127.0.0.1:{port}/?directConnection=true");
        Client::with_options(ClientOptions::parse(url).await.unwrap()).unwrap()
    }
}

/// Does not look for other members. A replica set would name an address that only works inside
/// the container.
pub fn only(server: HostPort) -> Connection {
    direct(Target {
        options: vec![("directConnection".to_owned(), "true".to_owned())],
        ..target(vec![server])
    })
}

pub fn signed_in(server: HostPort) -> Connection {
    Connection {
        sign_in: SignIn::Password,
        ..direct(Target {
            user: Some(USER.to_owned()),
            ..target(vec![server])
        })
    }
}

/// Fails after a few seconds instead of the full time for connecting.
pub fn impatient(connection: Connection) -> Connection {
    let limit = ("serverSelectionTimeoutMS".to_owned(), "4000".to_owned());
    Connection {
        target: Target {
            options: vec![limit],
            ..connection.target
        },
        ..connection
    }
}

pub fn with_password(connection: Connection) -> ConnectRequest {
    ConnectRequest {
        credentials: Arc::new(Password(Some(PASSWORD))),
        ..request(connection)
    }
}

pub async fn connect(request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
    MongoEngine::default().connect(request).await
}

/// Connects once the server has started.
pub async fn ready(connection: Connection, dial: Option<SocketAddr>) -> Arc<dyn Session> {
    let connected = async {
        loop {
            let attempt = ConnectRequest {
                dial,
                application_name: "readiness".to_owned(),
                ..with_password(connection.clone())
            };
            match connect(attempt).await {
                Ok(session) => return session,
                Err(_) => sleep(Duration::from_millis(200)).await,
            }
        }
    };
    timeout(Duration::from_secs(120), connected).await.unwrap()
}
