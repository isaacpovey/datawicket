use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Who is on the other end of the socket, as proved by macOS and never by the agent itself.
/// Grants are saved against this value, so two callers are the same agent when it is equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentIdentity {
    Verified {
        team: String,
        identifier: String,
    },
    Unverified {
        path: PathBuf,
        code_hash: Vec<u8>,
        script: Option<ScriptIdentity>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScriptIdentity {
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

/// Everything except `identity` is for display only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    pub identity: AgentIdentity,
    pub name: String,
    pub signer: Option<String>,
    pub path: PathBuf,
    pub started_by: Option<String>,
}
