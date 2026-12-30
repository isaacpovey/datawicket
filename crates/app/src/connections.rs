use std::{
    env,
    path::{Path, PathBuf},
    sync::Arc,
};

use datawicket_aws::{AwsProfiles, find_tool};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{
    Broker, BrokerSetup, ConnectionSetup, Connections, EngineRegistry, SystemClock,
};
use datawicket_secrets::{KeychainSealer, Secrets};
use datawicket_sqlserver::SqlServerEngine;
use datawicket_store::{OpenStore, Store};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};

use crate::{agents::AgentStore, error::AppError, services::ConnectionList};

const DATA_FILE: &str = "datawicket.db";
/// Sealed with a key that is not secret, so its rows look tampered with to every other build.
const DEVELOPMENT_DATA_FILE: &str = "development.db";

/// What lives outside the windows.
pub struct Backend {
    pub connections: Connections,
    pub broker: Broker,
    pub engines: EngineRegistry,
    pub store: Store,
    pub secrets: Arc<dyn Secrets>,
    pub tunnels: Arc<Tunnels>,
    pub aws: AwsProfiles,
    pub home: PathBuf,
}

impl Backend {
    pub fn list(&self) -> ConnectionList {
        ConnectionList {
            store: self.store.clone(),
            engines: self.engines.clone(),
        }
    }

    pub fn agents(&self) -> AgentStore {
        AgentStore::new(&self.store, self.broker.clone())
    }
}

/// `folder` has to exist.
pub async fn open(folder: &Path) -> Result<Backend, AppError> {
    let home = env::home_dir().ok_or(AppError::NoHomeFolder)?;
    let secrets = datawicket_secrets::open();
    let sealer = KeychainSealer::load(secrets.as_ref()).await?;
    let store = Store::open(OpenStore {
        path: folder.join(data_file()),
        sealer: Arc::new(sealer),
    })
    .await?;
    let engines = engines();
    let aws = AwsProfiles::default();
    let tunnels = Arc::new(Tunnels::new(tunnel_settings(home.clone())?));
    let connections = Connections::new(ConnectionSetup {
        engines: engines.clone(),
        store: store.clone(),
        secrets: Arc::clone(&secrets),
        aws: aws.clone(),
        tunnels: Arc::clone(&tunnels),
        clock: Arc::new(SystemClock),
    });
    let broker = Broker::new(BrokerSetup {
        connections: connections.clone(),
        store: store.clone(),
        clock: Arc::new(SystemClock),
    });
    Ok(Backend {
        connections,
        broker,
        engines,
        store,
        secrets,
        tunnels,
        aws,
        home,
    })
}

pub fn engines() -> EngineRegistry {
    EngineRegistry::new(vec![
        Arc::new(PostgresEngine::default()),
        Arc::new(MongoEngine::default()),
        Arc::new(SqlServerEngine::default()),
    ])
}

fn data_file() -> &'static str {
    let has_dev_secrets = cfg!(debug_assertions)
        && env::var_os("DATAWICKET_DEV_SECRETS").is_some_and(|value| value == "1");
    match has_dev_secrets {
        true => DEVELOPMENT_DATA_FILE,
        false => DATA_FILE,
    }
}

fn tunnel_settings(home: PathBuf) -> Result<TunnelSettings, AppError> {
    Ok(TunnelSettings {
        home,
        local_user: env::var("USER").map_err(AppError::NoUserName)?,
        ssh_agent: env::var_os("SSH_AUTH_SOCK").map(PathBuf::from),
        aws_tools: AwsTools {
            aws: tool_path("aws"),
            session_manager_plugin: tool_path("session-manager-plugin"),
        },
    })
}

/// Most people need neither tool. Opening a tunnel that does says which one is missing, and it
/// says so for an empty path too.
fn tool_path(name: &'static str) -> PathBuf {
    find_tool(name).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use datawicket_ui::Logo;

    use super::*;

    /// A connection is left out of the list when its engine has none.
    #[test]
    fn every_engine_has_a_logo() {
        for engine in engines().engines() {
            let descriptor = engine.descriptor();
            assert!(
                Logo::try_from(descriptor.logo).is_ok(),
                "{}",
                descriptor.name
            );
        }
    }
}
