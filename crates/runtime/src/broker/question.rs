use std::{fmt, sync::Arc};

use datawicket_core::{
    agent::Caller,
    connection::{AgentId, Connection, RequestId},
    engine::{Before, EngineError, Limits, Prepared, Preview},
    operation::{Operation, Risk},
};
use time::{Duration, OffsetDateTime};

use super::{
    covers::{WhyAsked, highest_risk},
    error::DecideError,
    limits::is_short_enough,
};

const ANSWER_WITHIN: Duration = Duration::minutes(10);
const MOST_PREVIEWS: usize = 10;

/// What an agent sent, and where it will run. Nothing the agent does later changes it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRequest {
    /// The agent knows its request by this.
    pub id: RequestId,
    pub agent: AgentId,
    pub caller: Caller,
    /// As it was when the agent asked. The request ends if it is changed.
    pub connection: Connection,
    pub(super) reader: Option<Box<Connection>>,
    pub source: String,
    /// The agent's own words.
    pub reason: String,
    pub limits: Limits,
    pub asked_at: OffsetDateTime,
}

/// New for each question, so an answer to one can never count for the next. One request can lead
/// to several, when a script turns out to do more than was approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestionId(pub(super) RequestId);

impl fmt::Display for QuestionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.0.fmt(formatter)
    }
}

/// Waits for the person to answer.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApproval {
    pub id: QuestionId,
    pub request: Arc<StoredRequest>,
    /// What the source will do, as far as is known.
    pub operations: Vec<AskedOperation>,
    /// False for a script, whose operations are a guess until it runs.
    pub complete: bool,
    pub moment: Moment,
    /// Approving covers one run up to this.
    pub risk: Risk,
    pub why: WhyAsked,
    pub asked_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    /// Something on the connection may have changed since the question was put.
    pub(super) is_out_of_date: bool,
}

/// When the question came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    BeforeItRan,
    /// It changed nothing yet, but may have read something. It starts from the beginning.
    WhileItRan {
        /// Which of the operations it could not go on without.
        needed: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct AskedOperation {
    pub operation: Operation,
    pub known: Known,
    pub extent: Extent,
    pub before: Before,
    /// Never shown to the agent.
    pub preview: OperationPreview,
}

/// How it became known what will run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    FromTheSource,
    /// The run came to it. Of a source that is known as a whole, it is one of the others, which
    /// turned out to do more than it seemed.
    FromRunningIt,
}

/// How much an entry says about what will run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// It runs as it is shown. Of a script, this is all of its text.
    Whole,
    /// A script sent more than is kept. The rest could be half of a filter.
    Cut,
    /// The text of a script names it, which may run any number of times, in another order and with
    /// others that are not named. So no count of it would be true.
    Named,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OperationPreview {
    /// Comes later. The person can answer without it.
    Awaited,
    Ready(Counted),
    /// It was counted, and then something ran on the connection that may have changed data. The
    /// number may be anything by now.
    OutOfDate(Counted),
    Failed(EngineError),
    /// One of too many, not [`Extent::Whole`], or on a connection that did not open.
    NotCounted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Counted {
    pub preview: Preview,
    pub sample: Sample,
    /// When counting began. Nobody notices what changes outside the app after that.
    pub at: OffsetDateTime,
}

/// Whether the rows of a preview are there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    Shown,
    /// They were too large to keep, which says nothing about how many match.
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub question: QuestionId,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    RunOnce,
    /// Runs this and lets the agent change data on this connection for an hour. Only for
    /// [`Risk::Change`].
    AllowChangesForAnHour,
    Reject {
        /// Goes back to the agent. At most 1,000 characters.
        note: Option<String>,
    },
}

/// What an answer comes to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ruling {
    Run,
    /// Also allows changes from now on, for an hour.
    RunAndGrant,
    Reject {
        note: Option<String>,
    },
    /// It came too late.
    Expire,
}

/// Something only the person can allow.
pub(super) struct Doubt {
    pub request: Arc<StoredRequest>,
    pub operations: Vec<AskedOperation>,
    pub complete: bool,
    pub moment: Moment,
    pub why: WhyAsked,
}

impl PendingApproval {
    pub(super) fn new((doubt, now): (Doubt, OffsetDateTime)) -> Self {
        let Doubt {
            request,
            operations,
            complete,
            moment,
            why,
        } = doubt;
        let counted = to_count(&operations);
        let operations = operations.into_iter().enumerate();
        let operations: Vec<_> = operations
            .map(|(index, asked)| AskedOperation {
                preview: match counted.contains(&index) {
                    true => OperationPreview::Awaited,
                    false => OperationPreview::NotCounted,
                },
                ..asked
            })
            .collect();
        Self {
            id: QuestionId(RequestId::generate()),
            risk: highest_risk(operations.iter().map(|asked| &asked.operation)),
            request,
            operations,
            complete,
            moment,
            why,
            asked_at: now,
            expires_at: now + ANSWER_WITHIN,
            is_out_of_date: false,
        }
    }

    /// `None` when there is no such operation.
    pub(super) fn show(&mut self, (index, preview): (usize, OperationPreview)) -> Option<()> {
        self.operations.get_mut(index)?.preview = match self.is_out_of_date {
            true => preview.out_of_date(),
            false => preview,
        };
        Some(())
    }

    /// Also what is still being counted, because nobody knows which state that sees.
    pub(super) fn mark_out_of_date(&mut self) {
        self.is_out_of_date = true;
        for asked in &mut self.operations {
            asked.preview = asked.preview.clone().out_of_date();
        }
    }

    /// Time that has run out wins over any answer.
    pub(super) fn ruling(
        &self,
        (verdict, now): (Verdict, OffsetDateTime),
    ) -> Result<Ruling, DecideError> {
        if now >= self.expires_at {
            return Ok(Ruling::Expire);
        }
        match (verdict, self.risk) {
            (Verdict::RunOnce, _) => Ok(Ruling::Run),
            (Verdict::AllowChangesForAnHour, Risk::Change) => Ok(Ruling::RunAndGrant),
            (Verdict::AllowChangesForAnHour, Risk::Read | Risk::High) => {
                Err(DecideError::OnlyForChanges)
            }
            (Verdict::Reject { note }, _) if note.as_deref().is_none_or(is_short_enough) => {
                Ok(Ruling::Reject { note })
            }
            (Verdict::Reject { .. }, _) => Err(DecideError::NoteTooLong),
        }
    }
}

impl OperationPreview {
    fn out_of_date(self) -> Self {
        match self {
            Self::Ready(counted) => Self::OutOfDate(counted),
            Self::Awaited | Self::OutOfDate(_) | Self::Failed(_) | Self::NotCounted => self,
        }
    }
}

/// Which operations are counted, and in which order. Plain reads come last, or some of them in
/// front would hide what a change does.
pub(super) fn to_count(operations: &[AskedOperation]) -> Vec<usize> {
    let indexed = operations.iter().enumerate();
    let whole = indexed.filter(|(_, asked)| asked.extent == Extent::Whole);
    let mut whole: Vec<_> = whole.collect();
    whole.sort_by_key(|(_, asked)| asked.operation.is_plain_read());
    let first = whole.into_iter().take(MOST_PREVIEWS);
    first.map(|(index, _)| index).collect()
}

impl AskedOperation {
    /// In the order they run, or a script and then what it names.
    pub(super) fn all_of(prepared: Prepared) -> Vec<Self> {
        let mut before = Before::OnlyReads;
        let operations = prepared.operations.into_iter().enumerate();
        let operations = operations.map(|(index, operation)| {
            let after = before.and_then(&operation);
            Self {
                operation,
                known: Known::FromTheSource,
                extent: match prepared.complete || index == 0 {
                    true => Extent::Whole,
                    false => Extent::Named,
                },
                before: std::mem::replace(&mut before, after),
                preview: OperationPreview::Awaited,
            }
        });
        operations.collect()
    }
}
