use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use datawicket_access::{Effect, Levels};
use datawicket_core::{
    agent::{AgentIdentity, Caller, ScriptIdentity},
    connection::{AgentId, Connection, RequestId},
    engine::Limits,
};
use datawicket_secrets::KeychainSealer;
use datawicket_store::{
    AccessLevels, Agent, Agents, Approval, History, HistoryEntry, OpenStore, Store,
};
use time::OffsetDateTime;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep},
};

use super::database::{Database, FakeEngine};
use crate::{
    broker::{
        AgentClient, AgentFailure, AgentRequest, AgentResult, Answer, Broker, BrokerError,
        BrokerSetup, DecideError, Outcome, PendingApproval, Verdict, client::ANSWERS_WITHIN,
    },
    connections::{
        Clock,
        tests::{
            fake_engine::FakeServer,
            world::{TestClock, World, direct, eventually, soon},
        },
    },
};

pub const ALLOW: Levels = Levels {
    read: Effect::Allow,
    change: Effect::Allow,
    high: Effect::Allow,
};
pub const ASK: Levels = Levels {
    read: Effect::Ask,
    change: Effect::Ask,
    high: Effect::Ask,
};
pub const READ_ONLY: Levels = Levels {
    read: Effect::Allow,
    change: Effect::Deny,
    high: Effect::Deny,
};
/// Reads run, the rest is asked.
pub const CAREFUL: Levels = Levels {
    read: Effect::Allow,
    ..ASK
};

/// Development, on which changes run and High risk is asked, with one agent that may see it.
pub struct Scene {
    pub world: World,
    pub database: Arc<Database>,
    pub broker: Broker,
    pub clock: Arc<HookedClock>,
    pub connection: Connection,
    pub agent: Agent,
    /// Stay connected until the test is over, or disconnects them.
    pub clients: Mutex<Vec<Arc<AgentClient>>>,
}

pub type AgentOutcome = Outcome<AgentFailure>;

type Hook = Box<dyn FnOnce() + Send>;

/// Does something at the moment the time is asked, such as between two steps of the gate.
pub struct HookedClock {
    pub inner: Arc<TestClock>,
    pub hook: Mutex<Option<Hook>>,
}

impl Clock for HookedClock {
    fn now(&self) -> OffsetDateTime {
        let hook = self.hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        self.inner.now()
    }
}

impl Scene {
    pub async fn new() -> Self {
        let database = Arc::new(Database::new());
        let engine = Arc::new(FakeEngine(Arc::clone(&database)));
        let world = World::with((Arc::new(FakeServer::new()), engine)).await;
        let connection = direct();
        world.save(connection.clone()).await;
        let agent = Agent {
            id: AgentId::generate(),
            name: "Claude Code".to_owned(),
            identity: verified("com.anthropic.claude-code"),
            signer: Some("Anthropic PBC".to_owned()),
            created_at: OffsetDateTime::UNIX_EPOCH,
            last_used_at: OffsetDateTime::UNIX_EPOCH,
            blocked: false,
            connections: BTreeSet::from([connection.id]),
        };
        let clock = Arc::new(HookedClock {
            inner: Arc::clone(&world.clock),
            hook: Mutex::default(),
        });
        let broker = Broker::new(BrokerSetup {
            connections: world.connections.clone(),
            store: world.store.clone(),
            clock: clock.clone(),
        });
        let scene = Self {
            world,
            database,
            broker,
            clock,
            connection,
            agent,
            clients: Mutex::default(),
        };
        scene.save_agent(&scene.agent).await;
        scene
    }

    pub async fn with(levels: Levels) -> Self {
        let scene = Self::new().await;
        scene.set_levels(levels).await;
        scene
    }

    /// The saved data, as the next start of the app finds it.
    pub async fn restarted(&self) -> Store {
        let sealer = KeychainSealer::load(self.world.secrets.as_ref()).await;
        let path = self.world.path.clone();
        let sealer = Arc::new(sealer.unwrap());
        Store::open(OpenStore { path, sealer }).await.unwrap()
    }

    pub fn agents(&self) -> Agents {
        Agents::new(self.world.store.clone())
    }

    pub async fn pair_reader(&self) -> Connection {
        use datawicket_core::connection::{ConnectionId, Reader, ReaderSource};
        let mut writer = self.connection.clone();
        let mut reader = writer.clone();
        reader.id = ConnectionId::generate();
        reader.target.hosts[0].host = "reader.shop.example".to_owned();
        self.world.save(reader.clone()).await;
        writer.target.reader = Some(Reader {
            source: ReaderSource::Saved(reader.id),
            fallback: true,
        });
        self.world.saved().update(writer).await.unwrap();
        reader
    }

    pub async fn save_agent(&self, agent: &Agent) {
        self.agents().save(agent.clone()).await.unwrap();
    }

    pub async fn set_levels(&self, levels: Levels) {
        let connection = self.connection.id;
        let levels = AccessLevels { connection, levels };
        self.world.saved().set_levels(levels).await.unwrap();
    }

    pub fn request(&self, source: &str) -> AgentRequest {
        AgentRequest {
            connection: self.connection.id,
            source: source.to_owned(),
            reason: "to answer a question about orders".to_owned(),
            limits: Limits {
                rows: 1000.try_into().unwrap(),
                bytes: None,
                time: Duration::from_secs(30),
            },
            answer_by: soon_enough(),
        }
    }

    /// The scene's agent, newly connected.
    pub fn client(&self) -> Arc<AgentClient> {
        let client = Arc::new(self.broker.client(caller(&self.agent.identity)));
        self.clients.lock().unwrap().push(Arc::clone(&client));
        client
    }

    pub fn disconnect_everyone(&self) {
        self.clients.lock().unwrap().clear();
    }

    pub async fn submit(&self, source: &str) -> Result<AgentOutcome, BrokerError> {
        self.client().submit(self.request(source)).await
    }

    /// Runs it to the end when nobody has to be asked.
    pub async fn outcome(&self, source: &str) -> AgentOutcome {
        self.submit(source).await.unwrap()
    }

    /// The call goes on while the test does something else.
    pub fn start(&self, source: &str) -> JoinHandle<Result<AgentOutcome, BrokerError>> {
        let (client, request) = (self.client(), self.request(source));
        tokio::spawn(async move { client.submit(request).await })
    }

    /// Sends it and waits for the 50 seconds to be over.
    pub async fn pending(&self, source: &str) -> RequestId {
        match self.outcome(source).await {
            Outcome::Pending { request, .. } | Outcome::Running { request } => request,
            Outcome::Done(_)
            | Outcome::Denied { .. }
            | Outcome::Rejected { .. }
            | Outcome::Expired { .. }
            | Outcome::StoppedPartWay { .. }
            | Outcome::Failed { .. } => panic!("it is over"),
        }
    }

    pub async fn question(&self) -> Arc<PendingApproval> {
        let mut approvals = self.broker.approvals();
        let waiting = soon(approvals.wait_for(|waiting| !waiting.is_empty())).await;
        Arc::clone(&waiting.unwrap()[0])
    }

    pub async fn decide(
        &self,
        (question, verdict): (&PendingApproval, Verdict),
    ) -> Result<(), DecideError> {
        let question = question.id;
        self.broker.decide(Answer { question, verdict }).await
    }

    pub async fn result(&self, request: RequestId) -> Result<AgentOutcome, BrokerError> {
        self.client().result((request, soon_enough())).await
    }

    pub async fn sees(&self, sent: &[&str]) {
        eventually(|| self.database.sent() == sent).await;
    }

    pub fn goes_on(&self) {
        self.database.goes_on.send_replace(true);
    }

    pub async fn approvals(&self) -> Vec<Approval> {
        let history = History::new(self.world.store.clone());
        let since = OffsetDateTime::UNIX_EPOCH;
        history.load_approvals(since).await.unwrap()
    }

    pub async fn history(&self) -> Vec<HistoryEntry> {
        let history = History::new(self.world.store.clone());
        history.load().await.unwrap()
    }

    /// Tokio only moves a paused clock once every task waits for something.
    pub async fn settles(&self) {
        sleep(Duration::from_millis(1)).await;
    }

    /// Does this at the next moment that the broker looks at its clock, before it goes on.
    pub fn at_next_look<F>(&self, work: impl FnOnce() -> F + Send + 'static)
    where
        F: Future<Output = ()>,
    {
        let elsewhere = move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            runtime.build().unwrap().block_on(work());
        };
        // The test's own runtime is busy with this very call.
        let hook: Hook = Box::new(|| thread::spawn(elsewhere).join().unwrap());
        *self.clock.hook.lock().unwrap() = Some(hook);
    }
}

/// When a call that starts now has to be answered.
pub fn soon_enough() -> Instant {
    Instant::now() + ANSWERS_WITHIN
}

pub fn verified(identifier: &str) -> AgentIdentity {
    AgentIdentity::Verified {
        team: "EXAMPLE123".to_owned(),
        identifier: identifier.to_owned(),
    }
}

pub fn unverified(file: u8) -> AgentIdentity {
    AgentIdentity::Unverified {
        path: PathBuf::from("/usr/local/bin/node"),
        code_hash: vec![1, 2, 3],
        script: Some(ScriptIdentity {
            path: PathBuf::from("/usr/local/lib/agent.js"),
            sha256: [file; 32],
        }),
    }
}

pub fn caller(identity: &AgentIdentity) -> Caller {
    Caller {
        identity: identity.clone(),
        name: "Claude Code".to_owned(),
        signer: Some("Anthropic PBC".to_owned()),
        path: PathBuf::from("/Applications/Claude Code"),
        started_by: Some("Terminal".to_owned()),
    }
}

impl<F: std::fmt::Debug> Outcome<F> {
    pub fn done(self) -> Arc<AgentResult> {
        let Self::Done(result) = self else {
            panic!("not done: {self:?}")
        };
        result
    }
}
