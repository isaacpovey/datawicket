use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seal(pub Vec<u8>);

/// Proves that a row granting access was written by this app.
pub trait Sealer: Send + Sync {
    fn seal(&self, content: &[u8]) -> Seal;
    fn verify(&self, content: &[u8], seal: &Seal) -> bool;
}
