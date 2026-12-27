//! From an agent's call to a run, a question or a no.

use std::sync::Arc;

use datawicket_core::{
    agent::Caller,
    connection::RequestId,
    engine::{EngineError, PrepareRequest, Prepared, Session},
};
use datawicket_store::Agent;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::{
    AgentRequest, Desk,
    covers::{Covers, WhyAsked, highest_risk},
    ending::Subject,
    error::Failure,
    limits::{MOST_OPERATIONS, MOST_TIME},
    outcome::{DenyReason, Outcome},
    question::{AskedOperation, Doubt, Moment, StoredRequest},
    run::Job,
    standing::Judgement,
};
use crate::connections::{Owner, SessionKey};

pub(super) struct Draft {
    pub id: RequestId,
    pub agent: Agent,
    pub caller: Caller,
    pub request: AgentRequest,
}

enum Checked {
    Runs(Job),
    Asks(Doubt),
    Denied((Subject, DenyReason)),
}

impl Desk {
    /// `gone` is cancelled when the agent left before it had an answer.
    pub(super) async fn check(self: Arc<Self>, (draft, gone): (Draft, CancellationToken)) {
        let id = draft.id;
        let checked = tokio::select! {
            biased;
            () = gone.cancelled() => Err(cancelled()),
            checked = timeout(MOST_TIME, self.judge((draft, &gone))) => {
                let too_late = EngineError::TimedOut(MOST_TIME);
                checked.unwrap_or(Err(Outcome::failed(Failure::Running(too_late))))
            }
        };
        match checked {
            Ok(Checked::Runs(job)) => self.run(job).await,
            Ok(Checked::Asks(doubt)) => self.ask((doubt, gone)).await,
            Ok(Checked::Denied((subject, reason))) => {
                let outcome = Outcome::denied(reason);
                // Whoever waits for the request hears of a failure.
                self.conclude((subject, outcome)).await.ok();
            }
            Err(outcome) => self.finish((id, outcome)),
        }
    }

    async fn judge(&self, (draft, gone): (Draft, &CancellationToken)) -> Result<Checked, Outcome> {
        let request = Arc::new(self.stored(draft).await?);
        let prepared = self.prepare(&request).await.map_err(Outcome::failed)?;
        // Again, because opening the connection can take a while.
        let standing = self.current(&request).await.map_err(Outcome::failed)?;
        let judgement = standing.judge_all(&self.rules, (&prepared.operations, self.clock.now()));
        let risk = highest_risk(&prepared.operations);
        let complete = prepared.complete;
        let known = AskedOperation::all_of(prepared);
        Ok(match judgement {
            Judgement::Allow => Checked::Runs(Job {
                request,
                operations: known,
                complete,
                covers: Covers::Rules { expected: risk },
                gone: gone.clone(),
            }),
            Judgement::Ask(reason) => Checked::Asks(Doubt {
                request,
                operations: known,
                complete,
                moment: Moment::BeforeItRan,
                why: WhyAsked::Rule(reason),
            }),
            Judgement::Deny(reason) => Checked::Denied((Subject::request((request, risk)), reason)),
        })
    }

    async fn prepare(&self, request: &StoredRequest) -> Result<Prepared, Failure> {
        let session = self.open_same(request).await?;
        let asked = PrepareRequest {
            source: &request.source,
            place: None,
        };
        let prepared = session.prepare(asked).await;
        let prepared = prepared.map_err(Failure::before_any_statement)?;
        match prepared.operations.len() <= MOST_OPERATIONS {
            true => Ok(prepared),
            false => Err(Failure::TooManyOperations),
        }
    }

    /// Fails before anything is opened when the agent may not see the connection.
    async fn stored(&self, draft: Draft) -> Result<StoredRequest, Outcome> {
        let Draft {
            id,
            agent,
            caller,
            request,
        } = draft;
        let failed = |error| Outcome::failed(Failure::Store(Arc::new(error)));
        self.note_use(&agent).await.map_err(failed)?;
        let rights = self.rights(agent.id).await.map_err(failed)?;
        rights.agent(request.connection).map_err(Outcome::denied)?;
        let connection = self.saved.load(request.connection).await.map_err(failed)?;
        let reader = match connection.target.saved_reader() {
            Some(id) => {
                rights.agent(id).map_err(Outcome::denied)?;
                Some(Box::new(self.saved.load(id).await.map_err(failed)?))
            }
            None => None,
        };
        Ok(StoredRequest {
            id,
            agent: agent.id,
            caller,
            connection,
            reader,
            source: request.source,
            reason: request.reason,
            limits: request.limits,
            asked_at: self.clock.now(),
        })
    }

    /// A session with what the connection was when the agent asked, or none.
    pub(super) async fn open_same(
        &self,
        request: &StoredRequest,
    ) -> Result<Arc<dyn Session>, Failure> {
        let key = SessionKey {
            connection: request.connection.id,
            owner: Owner::Agent(request.agent),
        };
        let opened = self.connections.open_with_settings(key).await;
        // Also when opening failed, because the change can be the reason.
        self.still_same_pair(request).await?;
        let (session, settings) = opened.map_err(Failure::Opening)?;
        // It can have been changed and changed back.
        let same_reader = match (settings.saved_reader(), &request.reader) {
            (Some(opened), Some(saved)) => opened.is_same_apart_from_its_place(saved),
            (None, None) => true,
            _ => false,
        };
        match same_reader
            && settings
                .writer
                .is_same_apart_from_its_place(&request.connection)
        {
            true => Ok(session),
            false => Err(Failure::ConnectionChanged),
        }
    }
}

pub(super) fn cancelled() -> Outcome {
    Outcome::failed(Failure::Running(EngineError::Cancelled))
}
