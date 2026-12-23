use std::collections::BTreeSet;

use async_trait::async_trait;
use datawicket_core::{
    engine::EngineError,
    operation::{Operation, Risk, Trait},
};

/// One statement of a source.
pub(crate) struct Classified {
    pub operation: Operation,
    /// Byte offset of the statement in the whole source.
    pub start: usize,
}

#[async_trait]
pub(crate) trait Classifier: Send + Sync {
    async fn classify(&self, source: &str) -> Result<Vec<Classified>, EngineError>;
}

/// Stands in until #11 parses statements. It cannot split, so the server refuses
/// a source with more than one statement.
pub(crate) struct AssumeHighRisk;

#[async_trait]
impl Classifier for AssumeHighRisk {
    async fn classify(&self, source: &str) -> Result<Vec<Classified>, EngineError> {
        Ok(vec![Classified {
            operation: Operation {
                summary: "run SQL".to_owned(),
                source: source.to_owned(),
                risk: Risk::High,
                objects: vec![],
                traits: BTreeSet::from([Trait::NotUnderstood]),
            },
            start: 0,
        }])
    }
}
