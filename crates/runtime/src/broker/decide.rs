use std::sync::Arc;

use datawicket_core::operation::Risk;
use datawicket_store::{ApprovalDecision, NewGrant, StoreError};
use time::Duration;

use super::{
    Desk,
    covers::Covers,
    ending::Subject,
    error::{DecideError, Failure},
    outcome::Outcome,
    question::{Answer, PendingApproval, Ruling, Verdict},
    run::Job,
    standing::AgentAccess,
};

const GRANT_LASTS: Duration = Duration::hours(1);

impl Desk {
    pub(super) async fn decide(self: Arc<Self>, answer: Answer) -> Result<(), DecideError> {
        match (&answer.verdict, self.agent_access().await?) {
            (Verdict::RunOnce | Verdict::AllowChangesForAnHour, AgentAccess::Paused) => {
                return Err(DecideError::Paused);
            }
            (Verdict::Reject { .. }, AgentAccess::Paused | AgentAccess::On)
            | (Verdict::RunOnce | Verdict::AllowChangesForAnHour, AgentAccess::On) => {}
        }
        // The broker does not end between the look and the start.
        let _running = self.running.token();
        if self.quit.is_cancelled() {
            return Err(DecideError::NotWaiting);
        }
        let ruled = self.requests.answer((answer, self.clock.now()))?;
        // A task of its own, because the question is gone even if the caller leaves.
        let running = self.running.clone();
        let carried_out = running.spawn(self.carry_out(ruled)).await;
        carried_out.map_err(StoreError::from)?
    }

    async fn carry_out(
        self: Arc<Self>,
        (question, ruling): (Arc<PendingApproval>, Ruling),
    ) -> Result<(), DecideError> {
        let subject = Subject::question(&question);
        let allowed = match ruling {
            Ruling::Run => {
                let approved = ApprovalDecision::Approved;
                self.write_down((&subject, approved)).await
            }
            Ruling::RunAndGrant => self.approve_for_an_hour(&subject).await,
            Ruling::Reject { note } => {
                let asked = question.moment;
                let rejected = Outcome::Rejected { note, asked };
                let written = self.conclude((subject, rejected)).await;
                return written.map_err(DecideError::Store);
            }
            Ruling::Expire => {
                let asked = question.moment;
                let written = self.conclude((subject, Outcome::Expired { asked })).await;
                return written
                    .map_err(DecideError::Store)
                    .and(Err(DecideError::NotWaiting));
            }
        };
        // Nothing runs that is not written down first.
        if let Err(error) = allowed {
            let error = Arc::new(error);
            let failure = Failure::Store(Arc::clone(&error));
            self.finish((question.request.id, Outcome::failed(failure)));
            return Err(DecideError::Store(error));
        }
        // The person wants it to run, whether or not the agent still waits.
        let (running, gone) = (self.running.clone(), self.quit.child_token());
        running.spawn(self.run(Job {
            request: Arc::clone(&question.request),
            operations: question.operations.clone(),
            complete: question.complete,
            covers: Covers::Approval {
                up_to: question.risk,
            },
            gone,
        }));
        Ok(())
    }

    async fn approve_for_an_hour(&self, subject: &Subject) -> Result<(), StoreError> {
        let approved = ApprovalDecision::ApprovedForAnHour;
        self.write_down((subject, approved)).await?;
        let grant = NewGrant {
            agent: subject.request.agent,
            connection: subject.request.connection.clone(),
            up_to: Risk::Change,
            until: self.clock.now() + GRANT_LASTS,
        };
        match self.agents.save_temporary_grant(grant).await {
            // The agent or the connection is not what it was, which the run finds out and tells.
            Err(StoreError::NotFound | StoreError::Tampered) => Ok(()),
            saved => saved,
        }
    }
}
