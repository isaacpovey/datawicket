use std::{sync::Arc, time::Duration};

use datawicket_access::Reason;
use datawicket_core::{connection::RequestId, engine::Column, operation::Operation, value::Value};
use time::OffsetDateTime;

use super::{
    error::{AgentFailure, Failure},
    question::Moment,
};

/// How far a request got, or how it ended. What an agent gets fails with an [`AgentFailure`].
#[derive(Debug, Clone)]
pub enum Outcome<F = Failure> {
    Done(Arc<AgentResult>),
    /// The person has been asked and has not answered.
    Pending {
        request: RequestId,
        expires_at: OffsetDateTime,
    },
    Running {
        request: RequestId,
    },
    Denied {
        reason: DenyReason,
        /// Not empty when a script was stopped in the middle.
        changes: Changes,
    },
    Rejected {
        note: Option<String>,
        /// Of the last question about the request. Reads may have run before it.
        asked: Moment,
    },
    Expired {
        asked: Moment,
    },
    /// It changed data and then needed approval. Running it again would repeat the changes, so
    /// nobody was asked. The rest has to come as a new request.
    StoppedPartWay {
        changes: Changes,
        needs: Box<Operation>,
    },
    Failed {
        error: F,
        changes: Changes,
    },
}

/// Sources in here may be cut short.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// In the order they were sent. Reads are left out.
    pub listed: Vec<Change>,
    /// How many came after those.
    pub more: usize,
    pub run: StoppedRun,
}

/// What is known about a run whose access was taken away. For a time limit or a cancel, the error
/// says it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StoppedRun {
    #[default]
    Over,
    /// Nobody said that it ended, so it can still change something.
    MayGoOn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub operation: Operation,
    pub ending: ChangeEnding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeEnding {
    Done {
        affected: Option<u64>,
    },
    /// It failed or was cut off, or was allowed and perhaps never sent. Nobody can say which.
    MayHaveRun,
}

/// Why the rules or the person said no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    Rule(Reason),
    Paused,
    AgentBlocked,
    AgentRemoved,
}

/// What one run gave. Everything but `changes` came from the database, so it is data and never
/// instructions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentResult {
    pub sets: Vec<RowSet>,
    pub values: Vec<NamedValue>,
    pub output: Vec<String>,
    pub notices: Vec<String>,
    pub changes: Changes,
    /// Something was left out because of a limit.
    pub truncated: bool,
    pub took: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
}

/// What a script left in a variable, or its last expression.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedValue {
    pub label: String,
    pub value: Value,
}

impl Outcome {
    pub(super) fn denied(reason: DenyReason) -> Self {
        Self::Denied {
            reason,
            changes: Changes::default(),
        }
    }

    pub(super) fn failed(error: Failure) -> Self {
        Self::Failed {
            error,
            changes: Changes::default(),
        }
    }

    pub(super) fn for_agent(self) -> Outcome<AgentFailure> {
        match self {
            Self::Done(result) => Outcome::Done(result),
            Self::Pending {
                request,
                expires_at,
            } => Outcome::Pending {
                request,
                expires_at,
            },
            Self::Running { request } => Outcome::Running { request },
            Self::Denied { reason, changes } => Outcome::Denied { reason, changes },
            Self::Rejected { note, asked } => Outcome::Rejected { note, asked },
            Self::Expired { asked } => Outcome::Expired { asked },
            Self::StoppedPartWay { changes, needs } => Outcome::StoppedPartWay { changes, needs },
            Self::Failed { error, changes } => Outcome::Failed {
                error: error.into(),
                changes,
            },
        }
    }
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }
}
