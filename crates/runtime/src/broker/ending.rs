//! The one way a request ends.

use std::sync::{Arc, Weak};

use datawicket_core::{connection::RequestId, operation::Risk};
use datawicket_store::{Approval, ApprovalDecision, StoreError};
use time::OffsetDateTime;

use super::{
    Desk,
    error::Failure,
    outcome::{Changes, Outcome},
    question::{PendingApproval, StoredRequest},
    requests::{Ended, RESULT_KEPT_FOR},
    until,
};
use crate::connections::Clock;

/// Of the source that is written down when it was denied by rule. Nobody read it, and an agent can
/// send as many as it likes.
const DENIED_SOURCE_BYTES: usize = 4 * 1024;

/// What a decision is about.
pub(super) struct Subject {
    /// Of the question, or of the request when nobody was asked.
    pub id: RequestId,
    pub request: Arc<StoredRequest>,
    pub risk: Risk,
    pub asked_at: OffsetDateTime,
}

impl Subject {
    pub(super) fn request((request, risk): (Arc<StoredRequest>, Risk)) -> Self {
        Self {
            id: request.id,
            asked_at: request.asked_at,
            request,
            risk,
        }
    }

    pub(super) fn question(question: &PendingApproval) -> Self {
        Self {
            id: question.id.0,
            request: Arc::clone(&question.request),
            risk: question.risk,
            asked_at: question.asked_at,
        }
    }
}

impl Desk {
    /// Ends a request that was read. What was decided is written down before anybody hears of it,
    /// and when that fails, they hear that instead.
    pub(super) async fn conclude(
        self: &Arc<Self>,
        (subject, outcome): (Subject, Outcome),
    ) -> Result<(), Arc<StoreError>> {
        let written = match decision(&outcome) {
            Some(decision) => self.write_down((&subject, decision)).await,
            None => Ok(()),
        };
        let written = written.map_err(Arc::new);
        let outcome = match &written {
            Ok(()) => outcome,
            Err(error) => Outcome::Failed {
                error: Failure::Store(Arc::clone(error)),
                changes: changes(outcome),
            },
        };
        self.finish((subject.request.id, outcome));
        written
    }

    /// For what nothing was decided about.
    pub(super) fn finish(self: &Arc<Self>, (id, outcome): (RequestId, Outcome)) {
        let at = self.clock.now();
        if let Some(kept) = self.requests.finish((id, outcome, at)) {
            let (desk, clock) = (Arc::downgrade(self), Arc::clone(&self.clock));
            tokio::spawn(forget_in_time((desk, clock, kept)));
        }
    }

    pub(super) async fn write_down(
        &self,
        (subject, decision): (&Subject, ApprovalDecision),
    ) -> Result<(), StoreError> {
        let request = &subject.request;
        let source = &request.source;
        let source = match decision {
            ApprovalDecision::Denied => &source[..source.floor_char_boundary(DENIED_SOURCE_BYTES)],
            ApprovalDecision::Approved
            | ApprovalDecision::ApprovedForAnHour
            | ApprovalDecision::Rejected
            | ApprovalDecision::Expired => source,
        };
        let approval = Approval {
            id: subject.id,
            agent: request.agent,
            connection: request.connection.id,
            source: source.to_owned(),
            reason: request.reason.clone(),
            risk: subject.risk,
            asked_at: subject.asked_at,
            decided_at: self.clock.now(),
            decision,
        };
        self.history.record_approval(approval).await
    }

    pub(super) fn drop_old_results(&self) {
        let oldest = self.clock.now() - RESULT_KEPT_FOR;
        self.requests.drop_results_before(oldest);
    }
}

/// Keeps nothing alive for the ten minutes, and stops waiting once the result is gone.
async fn forget_in_time((desk, clock, mut kept): (Weak<Desk>, Arc<dyn Clock>, Ended)) {
    let gone = async { while kept.changed().await.is_ok() {} };
    tokio::select! {
        () = gone => {}
        () = until(&*clock, clock.now() + RESULT_KEPT_FOR) => {
            if let Some(desk) = desk.upgrade() {
                desk.drop_old_results();
            }
        }
    }
}

/// `None` when the request ended without one.
fn decision(outcome: &Outcome) -> Option<ApprovalDecision> {
    match outcome {
        Outcome::Denied { .. } => Some(ApprovalDecision::Denied),
        Outcome::Rejected { .. } => Some(ApprovalDecision::Rejected),
        Outcome::Expired { .. } => Some(ApprovalDecision::Expired),
        Outcome::Done(_)
        | Outcome::Pending { .. }
        | Outcome::Running { .. }
        | Outcome::StoppedPartWay { .. }
        | Outcome::Failed { .. } => None,
    }
}

fn changes(outcome: Outcome) -> Changes {
    match outcome {
        Outcome::Denied { changes, .. }
        | Outcome::StoppedPartWay { changes, .. }
        | Outcome::Failed { changes, .. } => changes,
        Outcome::Done(_)
        | Outcome::Pending { .. }
        | Outcome::Running { .. }
        | Outcome::Rejected { .. }
        | Outcome::Expired { .. } => Changes::default(),
    }
}
