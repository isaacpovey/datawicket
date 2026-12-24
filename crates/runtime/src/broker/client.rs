use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use datawicket_core::{
    agent::Caller,
    connection::{ConnectionId, RequestId},
    engine::Limits,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{
    Broker, Desk,
    check::Draft,
    consent::SheetEnds,
    error::{AgentFailure, BrokerError},
    outcome::Outcome,
    requests::{Asker, Call},
};

/// How long a call waits before it says how far it got. Agents give up after a minute.
pub(super) const ANSWERS_WITHIN: Duration = Duration::from_secs(50);

/// One agent program for as long as it is connected. Dropping this stops everything that runs for
/// it, except what the person approved.
pub struct AgentClient {
    pub(super) desk: Arc<Desk>,
    pub(super) caller: Caller,
    /// Cancelled when the agent is gone.
    gone: CancellationToken,
    /// A connect sheet stays open only while somebody has this.
    pub(super) sheet: Mutex<Option<SheetEnds>>,
}

#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub connection: ConnectionId,
    pub source: String,
    /// The agent's own words, for the person.
    pub reason: String,
    /// Lowered to what agents get at most.
    pub limits: Limits,
}

impl Broker {
    /// For one connection of an agent, with who is on the other end of it.
    pub fn client(&self, caller: Caller) -> AgentClient {
        AgentClient {
            desk: Arc::clone(&self.desk),
            caller,
            gone: CancellationToken::new(),
            sheet: Mutex::default(),
        }
    }
}

impl AgentClient {
    /// Answers within 50 seconds, if only that it runs or that the person was asked. Giving up on
    /// the call before then stops the run, unless the person was asked about it.
    pub async fn submit(
        &self,
        request: AgentRequest,
    ) -> Result<Outcome<AgentFailure>, BrokerError> {
        let deadline = Instant::now() + ANSWERS_WITHIN;
        let request = request.within_limits()?;
        let desk = &self.desk;
        let active = (&self.caller.identity, Call::Active);
        let active = desk.requests.begin_call(active)?;
        let agent = self.agent(deadline).await?;
        let (id, ended) = active.into_request(Asker {
            agent: agent.id,
            connection: request.connection,
        });
        let gone = self.gone.child_token();
        let draft = Draft {
            id,
            agent,
            caller: self.caller.clone(),
            request,
        };
        tokio::spawn(Arc::clone(desk).check((draft, gone.clone())));
        let unanswered = gone.drop_guard();
        let outcome = desk.requests.wait_for((id, ended, Some(deadline))).await;
        unanswered.disarm();
        Ok(outcome.ok_or(BrokerError::UnknownRequest)?.for_agent())
    }

    /// Waits up to 50 seconds. Only for the agent that asked, and only while it may still see
    /// the connection.
    pub async fn result(&self, id: RequestId) -> Result<Outcome<AgentFailure>, BrokerError> {
        let deadline = Instant::now() + ANSWERS_WITHIN;
        let desk = &self.desk;
        let waiting = (&self.caller.identity, Call::ForResult);
        let _waiting = desk.requests.begin_call(waiting)?;
        desk.drop_old_results();
        let asker = desk.requests.asker(id);
        let asker = asker.ok_or(BrokerError::UnknownRequest)?;
        let agent = desk.known_agent(&self.caller).await?.map(|agent| agent.id);
        // Another agent, or the same one after it was removed and let in again.
        if agent != Some(asker.agent) {
            return Err(BrokerError::UnknownRequest);
        }
        let outcome = desk.requests.wait((id, Some(deadline))).await;
        let standing = desk.standing(asker.agent, asker.connection).await?;
        standing.agent().map_err(BrokerError::Denied)?;
        let outcome = outcome.ok_or(BrokerError::UnknownRequest)?;
        Ok(outcome.for_agent())
    }
}

impl Drop for AgentClient {
    fn drop(&mut self) {
        self.gone.cancel();
    }
}
