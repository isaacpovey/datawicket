use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{
    engine::{Gate, Refusal},
    operation::{Operation, Risk},
};

/// Decides for a person's own tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleGate {
    ReadOnly,
    Writable,
}

#[async_trait]
impl Gate for ConsoleGate {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        match (self, operation.risk) {
            (Self::Writable, Risk::Read | Risk::Change | Risk::High)
            | (Self::ReadOnly, Risk::Read) => Ok(()),
            (Self::ReadOnly, Risk::Change | Risk::High) => Err(Refusal::Denied),
        }
    }
}

pub(super) struct ReadOnly(pub Arc<dyn Gate>);

#[async_trait]
impl Gate for ReadOnly {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.0.admit(operation).await?;
        ConsoleGate::ReadOnly.admit(operation).await
    }
}
