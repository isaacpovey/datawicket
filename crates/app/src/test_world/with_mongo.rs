use std::{sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Connection, EngineId, Environment, HostPort, Target},
    engine::Session,
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};

use crate::{
    sidebar::person,
    test_world::{World, connection},
};

const PORT: u16 = 27017;
const MEMORY_BYTES: i64 = 640 * 1024 * 1024;
const CPU_NANOS: i64 = 1_000_000_000;
const START_TIME: Duration = Duration::from_secs(60);

pub struct Server {
    _container: ContainerAsync<GenericImage>,
    port: u16,
}

impl Server {
    /// The server may still be starting when this returns.
    pub async fn launch(version: &str) -> Self {
        let container = GenericImage::new("mongo", version)
            .with_exposed_port(PORT.tcp())
            .with_cmd(["mongod", "--bind_ip_all", "--wiredTigerCacheSizeGB", "0.25"])
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(PORT).await.unwrap();
        Self {
            _container: container,
            port,
        }
    }

    pub fn connection(&self) -> Connection {
        Connection {
            engine: EngineId("mongo".to_owned()),
            target: Target {
                hosts: vec![HostPort {
                    host: "127.0.0.1".to_owned(),
                    port: self.port,
                }],
                reader: None,
                discover_hosts: false,
                user: None,
                database: None,
                options: vec![],
            },
            ..connection(Environment::Development)
        }
    }
}

/// The first connection, once its server answers.
pub fn session(world: &World) -> Arc<dyn Session> {
    let id = world.connections[0].id;
    let answers = async {
        loop {
            match world.manager.open(person(id)).await {
                Ok(session) => return session,
                Err(_) => sleep(Duration::from_millis(200)).await,
            }
        }
    };
    world.block_on(async { timeout(START_TIME, answers).await.unwrap() })
}
