use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::catalog::ObjectRef;

/// Ordered from safest to most dangerous. The order is used to pick the strictest result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Read,
    Change,
    High,
}

/// Facts an engine can state about an operation. Access rules may match on them,
/// so a new engine reuses these instead of adding its own rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trait {
    ChangesSchema,
    DropsDatabase,
    /// An update or delete that touches every row or document.
    NoFilter,
    /// Calls something the engine cannot see into, such as a volatile function.
    HiddenEffects,
    /// The engine could not parse the source.
    NotUnderstood,
}

/// One thing the database will be asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    /// Plain words, for example `update orders`.
    pub summary: String,
    pub source: String,
    pub risk: Risk,
    pub objects: Vec<ObjectRef>,
    pub traits: BTreeSet<Trait>,
}

impl Operation {
    /// Whether nothing says that it could change anything.
    pub fn is_plain_read(&self) -> bool {
        self.risk == Risk::Read && self.traits.is_empty()
    }
}
