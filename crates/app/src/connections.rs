use std::{
    env,
    path::{Path, PathBuf},
    sync::Arc,
};

use datawicket_aws::{AwsProfiles, find_tool};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{ConnectionSetup, Connections, EngineRegistry, SystemClock};
use datawicket_secrets::KeychainSealer;
use datawicket_store::{OpenStore, Store};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};

use crate::error::AppError;

const DATA_FILE: &str = "datawicket.db";
/// Sealed with a key that is not secret, so its rows look tampered with to every other build.
const DEVELOPMENT_DATA_FILE: &str = "development.db";

/// `folder` has to exist.
pub async fn open(folder: &Path) -> Result<Connections, AppError> {
    let secrets = datawicket_secrets::open();
    let sealer = KeychainSealer::load(secrets.as_ref()).await?;
    let store = Store::open(OpenStore {
        path: folder.join(data_file()),
        sealer: Arc::new(sealer),
    })
    .await?;
    Ok(Connections::new(ConnectionSetup {
        engines: engines(),
        store,
        secrets,
        aws: AwsProfiles::default(),
        tunnels: Arc::new(Tunnels::new(tunnel_settings()?)),
        clock: Arc::new(SystemClock),
    }))
}

fn engines() -> EngineRegistry {
    EngineRegistry::new(vec![
        Arc::new(PostgresEngine::default()),
        Arc::new(MongoEngine::default()),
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

fn tunnel_settings() -> Result<TunnelSettings, AppError> {
    Ok(TunnelSettings {
        home: env::home_dir().ok_or(AppError::NoHomeFolder)?,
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
