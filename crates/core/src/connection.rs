use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! id {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }
        }
    };
}

id!(ConnectionId);
id!(FolderId);
id!(AgentId);
id!(RequestId);
id!(TabId);
id!(ServerConnectionId);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub parent: Option<FolderId>,
    pub name: String,
    pub position: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Development,
    Staging,
    Production,
}

/// Stable text id such as `postgres`. Stored in the database, so never rename one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EngineId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub id: ConnectionId,
    pub folder: Option<FolderId>,
    pub position: i64,
    pub name: String,
    pub engine: EngineId,
    pub environment: Environment,
    #[serde(default)]
    pub read_only: bool,
    pub target: Target,
    pub sign_in: SignIn,
    pub route: Route,
    pub tls: Tls,
}

impl Connection {
    pub fn can_pair_with(&self, reader: &Self) -> bool {
        self.id != reader.id
            && self.engine == reader.engine
            && self.environment == reader.environment
            && self.target.database == reader.target.database
            && reader.target.reader.is_none()
    }

    pub fn loses_reader(&self, (before, edited): (&Self, &Self)) -> bool {
        self.target.saved_reader() == Some(before.id)
            && self.can_pair_with(before)
            && !self.can_pair_with(edited)
    }

    pub fn at_reader(&self, address: &HostPort) -> Self {
        let mut connection = self.clone();
        connection.target.hosts = vec![address.clone()];
        connection.target.reader = None;
        connection
    }

    /// Where it is in the sidebar says nothing about where it leads.
    pub fn is_same_apart_from_its_place(&self, other: &Self) -> bool {
        let moved = Self {
            folder: other.folder,
            position: other.position,
            ..self.clone()
        };
        moved == *other
    }
}

pub const READ_PREFERENCE: &str = "readPreference";

impl Target {
    pub fn read_preference(&self) -> Option<&str> {
        self.options
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(READ_PREFERENCE))
            .map(|(_, value)| value.as_str())
    }

    pub fn saved_reader(&self) -> Option<ConnectionId> {
        match self.reader.as_ref()?.source {
            ReaderSource::Saved(id) => Some(id),
            ReaderSource::Address(_) => None,
        }
    }
}

/// What the user typed. `options` keeps engine-specific URL parameters
/// (`replicaSet`, `readPreference`, `search_path`) without teaching core about them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub hosts: Vec<HostPort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<Reader>,
    /// `mongodb+srv` style: one name that DNS expands into the real hosts.
    pub discover_hosts: bool,
    pub user: Option<String>,
    pub database: Option<String>,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reader {
    pub source: ReaderSource,
    /// Allow the writer to serve reads when the reader is unavailable.
    pub fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderSource {
    Address(HostPort),
    Saved(ConnectionId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPort {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignIn {
    None,
    /// The password itself lives in the Keychain under the connection id.
    Password,
    AwsIam {
        profile: String,
        region: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Route {
    Direct,
    Ssh {
        host: String,
        port: u16,
        user: String,
        key: Option<PathBuf>,
    },
    AwsSsm {
        instance: String,
        profile: String,
        region: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Tls {
    Off,
    /// Encrypts but does not check who answered. Never valid with [`SignIn::AwsIam`].
    Unverified,
    Verified {
        root_certificate: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInKind {
    None,
    Password,
    AwsIam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Direct,
    Ssh,
    AwsSsm,
}

impl SignIn {
    pub fn kind(&self) -> SignInKind {
        match self {
            Self::None => SignInKind::None,
            Self::Password => SignInKind::Password,
            Self::AwsIam { .. } => SignInKind::AwsIam,
        }
    }
}

impl Route {
    pub fn kind(&self) -> RouteKind {
        match self {
            Self::Direct => RouteKind::Direct,
            Self::Ssh { .. } => RouteKind::Ssh,
            Self::AwsSsm { .. } => RouteKind::AwsSsm,
        }
    }
}
