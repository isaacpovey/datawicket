use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use datawicket_core::{
    engine::{Gate, Refusal},
    operation::Operation,
};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use super::{
    Desk,
    covers::{Admission, Covers, WhyAsked},
    journal::{Halt, Journal},
    outcome::DenyReason,
    question::StoredRequest,
    standing::{Standing, has_changed},
};

/// One run, as the gate and whoever watches over it share it.
pub(super) struct Supervised {
    pub desk: Arc<Desk>,
    pub request: Arc<StoredRequest>,
    pub covers: Covers,
    pub cancel: CancellationToken,
    pub journal: Mutex<Journal>,
}

/// Reads the saved access again for every operation. It never waits for a person.
pub(super) struct AgentGate(pub Arc<Supervised>);

/// Why an operation may not be sent.
pub(super) enum Objection {
    Ask(WhyAsked),
    Deny(DenyReason),
}

#[async_trait]
impl Gate for AgentGate {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        loop {
            // From before it is read, so that no change goes unnoticed.
            let mut changes = self.0.desk.store.changes();
            let standing = self.0.desk.current(&self.0.request).await;
            let now = self.0.desk.clock.now();
            let mut journal = self.0.journal();
            if journal.lets_nothing_through() || self.0.cancel.is_cancelled() {
                return Err(Refusal::Denied);
            }
            if has_changed(&mut changes) {
                continue;
            }
            journal.reach(operation.risk);
            let halt = match standing {
                Err(failure) => Halt::Failed(failure),
                Ok(standing) => match self.0.objection((&standing, operation, now)) {
                    None => {
                        journal.admit(operation);
                        return Ok(());
                    }
                    Some(Objection::Deny(reason)) => Halt::Denied(reason),
                    Some(Objection::Ask(why)) => Halt::NeedsApproval {
                        needed: Box::new(journal.needed(operation)),
                        why,
                    },
                },
            };
            journal.halt(halt.clone());
            return Err(halt.into());
        }
    }
}

impl Supervised {
    pub(super) fn objection(
        &self,
        (standing, operation, now): (&Standing, &Operation, OffsetDateTime),
    ) -> Option<Objection> {
        let judgement = standing.judge(&self.desk.rules, (operation, now));
        match self.covers.admission((judgement, operation.risk)) {
            Admission::Admit => None,
            Admission::Ask(why) => Some(Objection::Ask(why)),
            Admission::Deny(reason) => Some(Objection::Deny(reason)),
        }
    }

    /// Whatever the gate looks at from now on is refused.
    pub(super) fn halt(&self, reason: Halt) {
        self.journal().halt(reason);
        self.cancel.cancel();
    }

    /// Nothing in here can be left half changed by a panic.
    pub(super) fn journal(&self) -> MutexGuard<'_, Journal> {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl From<Halt> for Refusal {
    fn from(halt: Halt) -> Self {
        match halt {
            Halt::NeedsApproval { needed, .. } => Self::NeedsApproval(Box::new(needed.operation)),
            Halt::Denied(_) | Halt::TimedOut(_) | Halt::Left | Halt::Failed(_) => Self::Denied,
        }
    }
}
