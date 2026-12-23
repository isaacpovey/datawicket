use std::sync::Arc;

use datawicket_core::{
    connection::{Environment, TabId},
    engine::{Limits, RunRequest},
};
use datawicket_runtime::ConsoleGate;
use tokio_util::sync::CancellationToken;

/// Whether a run may change data. Nothing else fills in a request's `read_only` and gate, so the
/// two always agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    Writable,
}

pub struct Run {
    pub tab: TabId,
    pub source: Arc<String>,
    pub limits: Limits,
    pub cancel: CancellationToken,
}

impl Access {
    /// Until somebody chooses.
    pub fn at_first(environment: Environment) -> Self {
        match environment {
            Environment::Production => Self::ReadOnly,
            Environment::Staging | Environment::Development => Self::Writable,
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::ReadOnly => Self::Writable,
            Self::Writable => Self::ReadOnly,
        }
    }

    pub fn request(self, run: Run) -> RunRequest {
        let (read_only, gate) = match self {
            Self::ReadOnly => (true, ConsoleGate::ReadOnly),
            Self::Writable => (false, ConsoleGate::Writable),
        };
        RunRequest {
            tab: run.tab,
            source: Arc::unwrap_or_clone(run.source),
            limits: run.limits,
            read_only,
            gate: Arc::new(gate),
            cancel: run.cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_production_starts_read_only() {
        for (environment, expected) in [
            (Environment::Production, Access::ReadOnly),
            (Environment::Staging, Access::Writable),
            (Environment::Development, Access::Writable),
        ] {
            assert_eq!(Access::at_first(environment), expected);
        }
    }
}
