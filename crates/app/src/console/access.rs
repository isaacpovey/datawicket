use std::{mem, sync::Arc};

use datawicket_core::{
    connection::{Connection, Environment, ServerConnectionId, TabId},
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
    pub schema: Option<String>,
    /// As in the [`RunRequest`].
    pub on: Option<ServerConnectionId>,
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
            schema: run.schema,
            on: run.on,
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
pub struct Writes(watch::Sender<Pending>);

#[derive(Debug, Default)]
pub struct Pending {
    running: usize,
    /// One ended, and nobody knows or heard how.
    has_unknown: bool,
}

/// One of them, until it is dropped.
#[derive(Debug)]
pub struct Write {
    pending: watch::Sender<Pending>,
    is_settled: bool,
}

impl Writes {
    pub fn start(&self) -> Write {
        self.0.send_modify(|pending| pending.running += 1);
        Write {
            pending: self.0.clone(),
            is_settled: false,
        }
    }

    pub fn are_running(&self) -> bool {
        self.0.borrow().running > 0
    }

    pub fn may_still_happen(&self) -> bool {
        self.are_running() || self.0.borrow().has_unknown
    }

    /// For a person who saw what there was to say about those that ended, and ran something new.
    pub fn forget_unknown(&self) {
        self.0
            .send_if_modified(|pending| mem::take(&mut pending.has_unknown));
    }

    pub fn changes(&self) -> watch::Receiver<Pending> {
        self.0.subscribe()
    }
}

impl Write {
    /// For whoever knows what became of it.
    pub fn settle(mut self) {
        self.is_settled = true;
    }
}

impl Drop for Write {
    fn drop(&mut self) {
        self.pending.send_modify(|pending| {
            pending.running -= 1;
            pending.has_unknown |= !self.is_settled;
        });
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
