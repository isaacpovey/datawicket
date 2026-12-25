use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use datawicket_access::{Effect, Levels};
use datawicket_core::{
    agent::{AgentIdentity, Caller},
    connection::{AgentId, ConnectionId},
    engine::Limits,
};
use datawicket_runtime::{
    AgentFailure, AgentRequest, Answer, BrokerError, Outcome, QuestionId, Verdict,
    VisibleConnection,
};
use datawicket_store::{AccessLevels, Agent, Agents, Connections};
use time::OffsetDateTime;
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;

use super::World;
use crate::agents::SavedAccess;

pub fn signed(name: &str) -> Caller {
    Caller {
        identity: AgentIdentity::Verified {
            team: "EXAMPLE123".to_owned(),
            identifier: format!("com.example.{name}"),
        },
        name: name.to_owned(),
        signer: Some("Example Ltd".to_owned()),
        path: PathBuf::from("/usr/local/bin").join(name),
        started_by: Some("Terminal".to_owned()),
    }
}

pub fn unverified(name: &str) -> Caller {
    let path = PathBuf::from("/usr/local/bin").join(name);
    Caller {
        identity: AgentIdentity::Unverified {
            path,
            code_hash: vec![7],
            script: None,
        },
        signer: None,
        ..signed(name)
    }
}

/// When a call that starts now has to be answered.
pub fn soon_enough() -> Instant {
    Instant::now() + Duration::from_secs(50)
}

/// Connected until it is dropped.
pub type Program = AbortOnDropHandle<Result<Vec<VisibleConnection>, BrokerError>>;

pub type Run = AbortOnDropHandle<Result<Outcome<AgentFailure>, BrokerError>>;

impl World {
    /// What the agent `helper` wants to run on the first connection, which it can see.
    pub fn helper_runs(&self, source: &str) -> Run {
        let connection = self.connections[0].id;
        if self.access().agents.is_empty() {
            self.save_agent("helper", &[connection]);
        }
        let client = self.broker.client(signed("helper"));
        let request = AgentRequest {
            connection,
            source: source.to_owned(),
            reason: "to tidy up".to_owned(),
            limits: Limits {
                rows: 10.try_into().unwrap(),
                bytes: None,
                time: Duration::from_secs(60),
            },
            answer_by: soon_enough(),
        };
        let running = self.bridge();
        running.run(async move { client.submit(request).await })
    }

    /// On the first connection, as with production.
    pub fn ask_about_reads(&self) {
        let levels = AccessLevels {
            connection: self.connections[0].id,
            levels: Levels {
                read: Effect::Ask,
                change: Effect::Ask,
                high: Effect::Ask,
            },
        };
        let connections = Connections::new(self.store.clone());
        self.block_on(connections.set_levels(levels)).unwrap();
    }

    pub fn answer(&self, (question, verdict): (QuestionId, Verdict)) {
        let answer = Answer { question, verdict };
        self.block_on(self.broker.decide(answer)).unwrap();
    }

    /// A program that wants to see the connections.
    pub fn program(&self, caller: Caller) -> Program {
        let client = self.broker.client(caller);
        let asking = self.bridge();
        asking.run(async move { client.connections(soon_enough()).await })
    }

    pub fn access(&self) -> SavedAccess {
        self.block_on(self.backend().agents().load()).unwrap()
    }

    /// One that was let in, and sees these.
    pub fn save_agent(&self, name: &str, connections: &[ConnectionId]) -> AgentId {
        let id = AgentId::generate();
        let caller = signed(name);
        let agent = Agent {
            id,
            name: caller.name,
            identity: caller.identity,
            signer: caller.signer,
            created_at: OffsetDateTime::now_utc(),
            last_used_at: OffsetDateTime::now_utc(),
            blocked: false,
            connections: BTreeSet::from_iter(connections.iter().copied()),
        };
        self.block_on(Agents::new(self.store.clone()).save(agent))
            .unwrap();
        id
    }

    pub fn sees(&self, agent: AgentId) -> BTreeSet<ConnectionId> {
        self.access().agent(agent).unwrap().connections.clone()
    }
}
