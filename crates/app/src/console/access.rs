use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, Environment, TabId},
    engine::{Limits, RunRequest},
};
use datawicket_runtime::ConsoleGate;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// Whether a run may change data. Nothing else fills in a request's `read_only` and gate, so the
/// two always agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    Writable,
}

pub struct Run {
    pub source: Arc<String>,
    pub database: Option<String>,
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

    pub fn gate(self) -> Arc<ConsoleGate> {
        Arc::new(match self {
            Self::ReadOnly => ConsoleGate::ReadOnly,
            Self::Writable => ConsoleGate::Writable,
        })
    }

    pub fn request(self, tab: TabId, run: Run) -> RunRequest {
        RunRequest {
            tab,
            source: Arc::unwrap_or_clone(run.source),
            database: run.database,
            limits: run.limits,
            read_only: self == Self::ReadOnly,
            gate: self.gate(),
            cancel: run.cancel,
        }
    }
}

/// Whether what a person allowed or answered on one connection still holds on the other.
pub fn is_same_place(one: &Connection, other: &Connection) -> bool {
    // Every field by name, so that a new one has to be sorted into one of the two groups.
    let Connection {
        folder: _,
        position: _,
        name: _,
        id,
        engine,
        environment,
        target,
        sign_in,
        route,
        tls,
    } = one;
    *id == other.id
        && *engine == other.engine
        && *environment == other.environment
        && *target == other.target
        && *sign_in == other.sign_in
        && *route == other.route
        && *tls == other.tls
}

/// Counts the runs of one tab that may change data and have not ended on the server.
#[derive(Clone, Default)]
pub struct Writes(watch::Sender<usize>);

/// One of them, until it is dropped.
pub struct Write(watch::Sender<usize>);

impl Writes {
    pub fn start(&self) -> Write {
        self.0.send_modify(|count| *count += 1);
        Write(self.0.clone())
    }

    pub fn are_running(&self) -> bool {
        *self.0.borrow() > 0
    }

    pub fn changes(&self) -> watch::Receiver<usize> {
        self.0.subscribe()
    }
}

impl Drop for Write {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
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
