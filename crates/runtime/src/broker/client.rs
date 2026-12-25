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
    error::{AgentFailure, BrokerError, Failure},
    expired::ExpiredSession,
    outcome::Outcome,
    requests::{Asker, Call},
};

/// How long a call waits before it says how far it got. Agents give up after a minute.
pub(crate) const ANSWERS_WITHIN: Duration = Duration::from_secs(50);

/// One agent program for as long as it is connected. Dropping this stops everything that runs for
/// it, except what the person approved.
pub struct AgentClient {
    pub(super) desk: Arc<Desk>,
    pub(super) caller: Caller,
    /// Cancelled when the agent is gone, or the app quits.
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
    /// Lowered to 50 seconds from now.
    pub answer_by: Instant,
}

impl Broker {
    /// For one connection of an agent, with who is on the other end of it.
    pub fn client(&self, caller: Caller) -> AgentClient {
        AgentClient {
            desk: Arc::clone(&self.desk),
            caller,
            gone: self.desk.quit.child_token(),
            sheet: Mutex::default(),
        }
    }
}

impl AgentClient {
    /// Answers by the time that the request names, if only that it runs or that the person was
    /// asked. Giving up on the call before then stops the run, unless the person was asked about
    /// it.
    pub async fn submit(
        &self,
        request: AgentRequest,
    ) -> Result<Outcome<AgentFailure>, BrokerError> {
        let deadline = request.answer_by.min(Instant::now() + ANSWERS_WITHIN);
        let request = request.within_limits()?;
        let desk = &self.desk;
        let active = (&self.caller.identity, Call::Active);
        let active = desk.requests.begin_call(active)?;
        let agent = self.until_the_end(self.agent(deadline)).await?;
        // Without time to say what became of it, nobody could ask for it later.
        if deadline <= Instant::now() {
            return Err(AgentFailure::TimedOut(ANSWERS_WITHIN).into());
        }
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
        let check = Arc::clone(desk).check((draft, gone.clone()));
        desk.running.spawn(check);
        let unanswered = gone.drop_guard();
        let outcome = desk.requests.wait_for((id, ended, Some(deadline))).await;
        unanswered.disarm();
        Ok(self.tell(outcome.ok_or(BrokerError::UnknownRequest)?))
    }

    /// Only for the agent that asked, and only while it may still see the connection.
    pub async fn result(
        &self,
        asked: (RequestId, Instant),
    ) -> Result<Outcome<AgentFailure>, BrokerError> {
        self.until_the_end(self.kept_result(asked)).await
    }

    /// Gives up on the call once the broker ends, which waits for that.
    pub(super) async fn until_the_end<T>(
        &self,
        call: impl Future<Output = Result<T, BrokerError>>,
    ) -> Result<T, BrokerError> {
        let _running = self.desk.running.token();
        tokio::select! {
            biased;
            () = self.desk.quit.cancelled() => Err(BrokerError::Ending),
            answer = call => answer,
        }
    }

    async fn kept_result(
        &self,
        (id, answer_by): (RequestId, Instant),
    ) -> Result<Outcome<AgentFailure>, BrokerError> {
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
        let outcome = desk.requests.wait((id, Some(answer_by))).await;
        let standing = desk.standing(asker.agent, asker.connection).await?;
        standing.agent().map_err(BrokerError::Denied)?;
        Ok(self.tell(outcome.ok_or(BrokerError::UnknownRequest)?))
    }

    pub(super) fn hears(&self, failure: Failure) -> AgentFailure {
        self.announce_expired_session(&failure);
        failure.into()
    }

    fn tell(&self, outcome: Outcome) -> Outcome<AgentFailure> {
        if let Outcome::Failed { error, .. } = &outcome {
            self.announce_expired_session(error);
        }
        outcome.for_agent()
    }

    /// An agent can only pass on that the person has to sign in, so the person hears it too.
    fn announce_expired_session(&self, failure: &Failure) {
        if let Some(profile) = failure.expired_profile() {
            let session = ExpiredSession {
                profile: profile.to_owned(),
                agent: self.caller.identity.clone(),
                name: self.caller.name.clone(),
            };
            let now = self.desk.clock.now();
            self.desk.expired_sessions.announce((session, now));
        }
    }
}

impl Drop for AgentClient {
    fn drop(&mut self) {
        self.gone.cancel();
    }
}
