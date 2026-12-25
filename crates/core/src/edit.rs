use serde::{Deserialize, Serialize};

use crate::{catalog::ObjectRef, value::Value};

/// A change made in the grid or tree that has not been saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowEdit {
    pub object: ObjectRef,
    pub change: RowChange,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RowChange {
    Insert {
        fields: Vec<(String, Value)>,
    },
    Update {
        key: Vec<(String, Value)>,
        fields: Vec<FieldChange>,
    },
    /// The whole document, which keeps its key. Engines without documents refuse this.
    Replace {
        key: Vec<(String, Value)>,
        before: Vec<(String, Value)>,
        after: Vec<(String, Value)>,
    },
    /// `before` is the whole row as it was shown. Engines refuse one that leaves something out.
    Delete {
        key: Vec<(String, Value)>,
        before: Vec<(String, Value)>,
    },
}

/// `before` goes in the filter, so a row changed by someone else matches nothing
/// and the save fails instead of overwriting their work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldChange {
    pub path: Vec<String>,
    pub before: Value,
    pub after: Value,
}

/// What the save bar shows. `source` is display text; engines run bound parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedEdit {
    pub source: String,
}
