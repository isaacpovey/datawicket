//! The one place that decides whether an agent's request runs.

mod asking;
mod check;
mod client;
mod consent;
mod covers;
mod decide;
mod ending;
mod error;
mod expired;
mod gate;
mod journal;
mod limits;
mod listing;
mod outcome;
mod question;
mod requests;
mod result;
mod run;
mod size;
mod standing;
#[cfg(test)]
pub(crate) mod tests;

use std::{sync::Arc, time::Duration};

use datawicket_access::Access;
use datawicket_core::connection::RequestId;
use datawicket_store::{
    Agents, Connections as SavedConnections, History, Settings, Store, StoreError,
};
use time::OffsetDateTime;
use tokio::{
    sync::{broadcast, watch},
    time::sleep,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) use self::{client::ANSWERS_WITHIN, limits::MOST_ROWS};
pub use self::{
    client::{AgentClient, AgentRequest},
    consent::{Appears, ConsentAnswer, ConsentId, ConsentVerdict, PendingConsent},
    covers::WhyAsked,
    error::{AgentFailure, BrokerError, DecideError, Failure},
    expired::ExpiredSession,
    listing::{Described, ObjectOf, VisibleConnection},
    outcome::{
        AgentResult, Change, ChangeEnding, Changes, DenyReason, NamedValue, Outcome, RowSet,
        StoppedRun,
    },
    question::{
        Answer, AskedOperation, Counted, Extent, Known, Moment, OperationPreview, PendingApproval,
        QuestionId, Sample, StoredRequest, Verdict,
    },
    standing::{AgentAccess, UNTRUSTED_LEVELS, access_lasts},
};
use self::{consent::Consents, expired::ExpiredSessions, requests::Requests};
use crate::connections::{Clock, Connections};

/// Tokio's clock stands still while the Mac sleeps, so a long wait has to look again.
const LOOKS_AGAIN_AFTER: Duration = Duration::from_secs(30);

pub struct BrokerSetup {
    pub connections: Connections,
    pub store: Store,
    pub clock: Arc<dyn Clock>,
}

/// Made once per app run. Everything here has to be awaited on Tokio.
#[derive(Clone)]
pub struct Broker {
    desk: Arc<Desk>,
}

struct Desk {
    connections: Connections,
    saved: SavedConnections,
    agents: Agents,
    history: History,
    settings: Settings,
    store: Store,
    rules: Access,
    clock: Arc<dyn Clock>,
    requests: Requests,
    consents: Consents,
    expired_sessions: ExpiredSessions,
    quit: CancellationToken,
    running: TaskTracker,
}

impl Broker {
    pub fn new(setup: BrokerSetup) -> Self {
        let BrokerSetup {
            connections,
            store,
            clock,
        } = setup;
        let desk = Desk {
            connections,
            saved: SavedConnections::new(store.clone()),
            agents: Agents::new(store.clone()),
            history: History::new(store.clone()),
            settings: Settings::new(store.clone()),
            store,
            rules: Access::default(),
            clock,
            requests: Requests::new(),
            consents: Consents::new(),
            expired_sessions: ExpiredSessions::new(),
            quit: CancellationToken::new(),
            running: TaskTracker::new(),
        };
        Self {
            desk: Arc::new(desk),
        }
    }

    /// For the person, who may see every result and all of a failure. Waits until there is one.
    /// `None` when it is no longer kept.
    pub async fn finished(&self, request: RequestId) -> Option<Outcome> {
        self.desk.drop_old_results();
        self.desk.requests.wait((request, None)).await
    }

    /// What the person has to answer, oldest first.
    pub fn approvals(&self) -> watch::Receiver<Vec<Arc<PendingApproval>>> {
        self.desk.requests.waiting()
    }

    /// Works once for each question.
    pub async fn decide(&self, answer: Answer) -> Result<(), DecideError> {
        Arc::clone(&self.desk).decide(answer).await
    }

    pub fn consent(&self) -> watch::Receiver<Option<Arc<PendingConsent>>> {
        self.desk.consents.shown()
    }

    /// The person does not want to answer now. The question stays open while somebody waits for it,
    /// but nobody is asked about this program again for a while.
    pub fn put_aside(&self, consent: ConsentId) {
        self.desk.put_aside(consent);
    }

    /// Works once for each question, unless a connection was changed after it was shown. Then
    /// nothing is saved, and the question waits for another answer.
    pub async fn decide_consent(&self, answer: ConsentAnswer) -> Result<(), DecideError> {
        Arc::clone(&self.desk).decide_consent(answer).await
    }

    /// Each time an agent was told that the person has to sign in again, but not twice within ten
    /// minutes for the same profile.
    pub fn expired_sessions(&self) -> broadcast::Receiver<ExpiredSession> {
        self.desk.expired_sessions.subscribe()
    }

    pub async fn agent_access(&self) -> Result<AgentAccess, StoreError> {
        self.desk.agent_access().await
    }

    /// Starts nothing from here on, and takes back what the person was asked. Waits until
    /// everything that runs was cancelled on its server and written down.
    pub async fn shut_down(&self) {
        self.desk.quit.cancel();
        self.desk.running.close();
        self.desk.running.wait().await;
    }

    /// Pausing also stops what runs, takes back what the person was asked and ends all temporary
    /// access. It lasts until it is switched on again.
    pub async fn set_agent_access(&self, access: AgentAccess) -> Result<(), StoreError> {
        // A task of its own, because a sheet must not stay open when the caller leaves.
        tokio::spawn(Arc::clone(&self.desk).set_agent_access(access)).await?
    }
}

async fn until(clock: &dyn Clock, at: OffsetDateTime) {
    // Fails for a negative duration, which means the time has come.
    while let Ok(left) = Duration::try_from(at - clock.now())
        && !left.is_zero()
    {
        sleep(left.min(LOOKS_AGAIN_AFTER)).await;
    }
}
