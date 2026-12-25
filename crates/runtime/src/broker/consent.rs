use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    mem,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::{
    agent::{AgentIdentity, Caller},
    connection::{AgentId, Connection},
};
use datawicket_store::{Agent, StoreError};
use time::{Duration, OffsetDateTime};
use tokio::{
    sync::watch,
    time::{Instant, timeout_at},
};
use uuid::Uuid;

use super::{
    AgentClient, Desk,
    error::{BrokerError, DecideError},
    standing::{AgentAccess, find_agent},
    until,
};

const CONSENT_LASTS: Duration = Duration::minutes(10);
/// How long nobody is asked about a program again after it was refused, put aside or not answered.
const RESTS_FOR: Duration = Duration::minutes(10);
/// A program that leaves twice in this time rests too. By connecting over and over it could
/// otherwise keep a sheet on the screen that is gone before anybody can press Block.
const LEAVES_ONCE_IN: Duration = Duration::minutes(1);

/// After this many sheets that were put aside or whose program left, no more open by themselves.
/// All programs count together, because one can copy itself to a new path each time.
const MOST_UNANSWERED: usize = 3;
const UNANSWERED_COUNTS_FOR: Duration = Duration::minutes(10);

/// How long the next sheet is held for the program that was turned away first.
const HELD_FOR: Duration = Duration::minutes(1);
const MOST_TURNED_AWAY: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConsentId(Uuid);

/// An agent that nobody has let in yet. The caller's identity says whether it is verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingConsent {
    pub id: ConsentId,
    pub caller: Caller,
    pub asked_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub appears: Appears,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appears {
    ByItself,
    /// Too many came before it that nobody answered, so it waits until the person opens it.
    WhenOpened,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentAnswer {
    pub consent: ConsentId,
    pub verdict: ConsentVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentVerdict {
    /// May see these, as the person was shown them, and no others.
    Connect { connections: Vec<Connection> },
    /// Refuses the agent from now on, without asking again.
    Block,
}

/// Asks about one unknown agent at a time.
pub(super) struct Consents {
    sheets: Mutex<Sheets>,
    shown: watch::Sender<Option<Arc<PendingConsent>>>,
}

#[derive(Default)]
struct Sheets {
    open: Option<Sheet>,
    closed: u64,
    /// Until when nobody is asked about a program.
    resting: HashMap<Program, OffsetDateTime>,
    /// When a program last left while its sheet was open.
    left: HashMap<Program, OffsetDateTime>,
    /// When a question was put aside or its program left, since the person last answered one.
    unanswered: HashMap<ConsentId, OffsetDateTime>,
    /// Those that asked while another sheet was open, in that order. Otherwise a program could
    /// keep the sheet by copying itself to another path.
    turned_away: VecDeque<Program>,
    held_until: Option<OffsetDateTime>,
}

/// Where an agent comes from. A program that changes one byte is another agent, but not another
/// program.
#[derive(PartialEq, Eq, Hash)]
struct Program {
    path: PathBuf,
    script: Option<PathBuf>,
}

struct Sheet {
    consent: Arc<PendingConsent>,
    stage: SheetStage,
    /// Tells everyone who waits for it. `None` while it is open.
    end: End,
}

#[derive(PartialEq, Eq)]
enum SheetStage {
    Waiting,
    /// Being saved. What ends the sheet meanwhile counts only if the answer does not.
    Answered {
        ended: Option<SheetEnd>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SheetEnd {
    /// What the person decided is saved.
    Connected,
    Blocked,
    NotSaved,
    Expired,
    Paused,
    /// Everybody who asked is gone.
    Left,
}

type End = watch::Sender<Option<SheetEnd>>;
/// Whoever has one waits for the sheet.
pub(super) type SheetEnds = watch::Receiver<Option<SheetEnd>>;

/// How often a question had been closed when the saved agents were read.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen(u64);

enum Joined {
    /// Something was decided since the agents were read.
    ReadAgain,
    AnotherAgent,
    Resting,
    Opened(Arc<PendingConsent>, End),
    Waiting(SheetEnds),
}

impl Program {
    fn of(caller: &Caller) -> Self {
        let script = match &caller.identity {
            AgentIdentity::Unverified {
                script: Some(script),
                ..
            } => Some(script.path.clone()),
            AgentIdentity::Unverified { script: None, .. } | AgentIdentity::Verified { .. } => None,
        };
        Self {
            path: caller.path.clone(),
            script,
        }
    }
}

impl Consents {
    pub(super) fn new() -> Self {
        Self {
            sheets: Mutex::default(),
            shown: watch::Sender::new(None),
        }
    }

    pub(super) fn shown(&self) -> watch::Receiver<Option<Arc<PendingConsent>>> {
        self.shown.subscribe()
    }

    fn seen(&self) -> Seen {
        Seen(self.sheets().closed)
    }

    fn join(&self, (caller, seen, now): (&Caller, Seen, OffsetDateTime)) -> Joined {
        let mut sheets = self.sheets();
        if Seen(sheets.closed) != seen {
            return Joined::ReadAgain;
        }
        if let Some(sheet) = &sheets.open
            && sheet.consent.caller.identity == caller.identity
        {
            return Joined::Waiting(sheet.end.subscribe());
        }
        let program = Program::of(caller);
        sheets.resting.retain(|_, until| now < *until);
        if sheets.resting.contains_key(&program) {
            return Joined::Resting;
        }
        if sheets.open.is_some() || !sheets.has_turn((&program, now)) {
            sheets.turn_away(program);
            return Joined::AnotherAgent;
        }
        // Either it was the first of them, or that one did not ask again in time.
        sheets.turned_away.pop_front();
        sheets.turned_away.retain(|other| *other != program);
        let consent = Arc::new(PendingConsent {
            id: ConsentId(Uuid::now_v7()),
            caller: caller.clone(),
            asked_at: now,
            expires_at: now + CONSENT_LASTS,
            appears: sheets.next_appears(now),
        });
        self.shown.send_replace(Some(Arc::clone(&consent)));
        let end = watch::Sender::new(None);
        sheets.open = Some(Sheet {
            consent: Arc::clone(&consent),
            stage: SheetStage::Waiting,
            end: end.clone(),
        });
        Joined::Opened(consent, end)
    }

    /// Works once.
    fn answer(
        &self,
        (id, now): (ConsentId, OffsetDateTime),
    ) -> Result<Arc<PendingConsent>, DecideError> {
        let mut sheets = self.sheets();
        match &mut sheets.open {
            Some(
                sheet @ Sheet {
                    stage: SheetStage::Waiting,
                    ..
                },
            ) if sheet.consent.id == id && now < sheet.consent.expires_at => {
                sheet.stage = SheetStage::Answered { ended: None };
                Ok(Arc::clone(&sheet.consent))
            }
            Some(_) | None => Err(DecideError::NotWaiting),
        }
    }

    /// After an answer that was not saved, because it was about something that had changed.
    fn ask_again(&self, now: OffsetDateTime) {
        let mut sheets = self.sheets();
        let Some(sheet) = &mut sheets.open else {
            return;
        };
        match mem::replace(&mut sheet.stage, SheetStage::Waiting) {
            SheetStage::Answered { ended: Some(end) } => self.close((&mut sheets, end, now)),
            SheetStage::Answered { ended: None } | SheetStage::Waiting => {}
        }
    }

    fn put_aside(&self, (id, now): (ConsentId, OffsetDateTime)) {
        let mut sheets = self.sheets();
        let open = sheets.open.as_ref().filter(|sheet| sheet.consent.id == id);
        if let Some(program) = open.map(|sheet| Program::of(&sheet.consent.caller)) {
            sheets.unanswered.insert(id, now);
            sheets.rest((program, now));
        }
    }

    fn withdraw(&self, (id, end, now): (ConsentId, SheetEnd, OffsetDateTime)) {
        let mut sheets = self.sheets();
        if sheets
            .open
            .as_ref()
            .is_some_and(|sheet| sheet.consent.id == id)
        {
            self.end((&mut sheets, end, now));
        }
    }

    /// An answer that is being saved still counts.
    pub(super) fn pause(&self, now: OffsetDateTime) {
        let mut sheets = self.sheets();
        // Whoever read that agents may connect has to read again before opening another.
        sheets.closed += 1;
        self.end((&mut sheets, SheetEnd::Paused, now));
    }

    fn end(&self, (sheets, end, now): (&mut Sheets, SheetEnd, OffsetDateTime)) {
        match sheets.open.as_mut().map(|sheet| &mut sheet.stage) {
            Some(SheetStage::Answered { ended }) => *ended = Some(end),
            Some(SheetStage::Waiting) => self.close((sheets, end, now)),
            None => {}
        }
    }

    fn close(&self, (sheets, end, now): (&mut Sheets, SheetEnd, OffsetDateTime)) {
        let Some(sheet) = sheets.open.take() else {
            return;
        };
        let program = Program::of(&sheet.consent.caller);
        match end {
            SheetEnd::Blocked => {
                sheets.unanswered.clear();
                sheets.rest((program, now));
            }
            SheetEnd::Expired => sheets.rest((program, now)),
            SheetEnd::Connected => {
                sheets.unanswered.clear();
                sheets.resting.remove(&program);
            }
            SheetEnd::Left => {
                // It can have been put aside before.
                sheets.unanswered.entry(sheet.consent.id).or_insert(now);
                sheets.leave((program, now));
            }
            SheetEnd::NotSaved | SheetEnd::Paused => {}
        }
        sheets.held_until = Some(now + HELD_FOR);
        sheets.closed += 1;
        self.shown.send_replace(None);
        sheet.end.send_replace(Some(end));
    }

    /// Nothing in here can be left half changed by a panic.
    fn sheets(&self) -> MutexGuard<'_, Sheets> {
        self.sheets.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sheets {
    fn has_turn(&self, (program, now): (&Program, OffsetDateTime)) -> bool {
        let first = self.turned_away.front();
        first.is_none_or(|first| first == program) || self.held_until.is_none_or(|it| now >= it)
    }

    fn next_appears(&mut self, now: OffsetDateTime) -> Appears {
        self.unanswered
            .retain(|_, at| now - *at < UNANSWERED_COUNTS_FOR);
        match self.unanswered.len() < MOST_UNANSWERED {
            true => Appears::ByItself,
            false => Appears::WhenOpened,
        }
    }

    fn rest(&mut self, (program, now): (Program, OffsetDateTime)) {
        self.turned_away.retain(|other| *other != program);
        self.resting.insert(program, now + RESTS_FOR);
    }

    fn leave(&mut self, (program, now): (Program, OffsetDateTime)) {
        self.left.retain(|_, left| now - *left < LEAVES_ONCE_IN);
        match self.left.remove(&program) {
            Some(_) => self.rest((program, now)),
            None => {
                self.left.insert(program, now);
            }
        }
    }

    fn turn_away(&mut self, program: Program) {
        if self.turned_away.len() < MOST_TURNED_AWAY && !self.turned_away.contains(&program) {
            self.turned_away.push_back(program);
        }
    }
}

impl AgentClient {
    /// The saved agent behind this. Asks the person about one that is not known, once.
    pub(super) async fn agent(&self, deadline: Instant) -> Result<Agent, BrokerError> {
        let desk = &self.desk;
        loop {
            let seen = desk.consents.seen();
            if let Some(agent) = desk.known_agent(&self.caller).await? {
                return Ok(agent);
            }
            let joined = desk.consents.join((&self.caller, seen, desk.clock.now()));
            let mut ends = match joined {
                Joined::ReadAgain => continue,
                Joined::AnotherAgent => return Err(BrokerError::AnotherAgentIsAsking),
                Joined::Resting => return Err(BrokerError::AskedRecently),
                Joined::Opened(consent, end) => {
                    let ends = end.subscribe();
                    tokio::spawn(Arc::clone(desk).watch_sheet((consent, end)));
                    ends
                }
                Joined::Waiting(ends) => ends,
            };
            // A call gives up long before the person has to answer.
            self.wait_for_sheet(ends.clone());
            let end = timeout_at(deadline, ends.wait_for(Option::is_some)).await;
            let end = end.or(Err(BrokerError::AwaitingConsent))?;
            match end.ok().and_then(|end| *end) {
                // The agents have it now, or it closed just before this one joined.
                Some(SheetEnd::Connected | SheetEnd::Blocked | SheetEnd::Left) => {}
                Some(SheetEnd::NotSaved) => return Err(BrokerError::ConsentNotSaved),
                Some(SheetEnd::Paused) => return Err(BrokerError::Paused),
                Some(SheetEnd::Expired) | None => return Err(BrokerError::ConsentExpired),
            }
        }
    }

    /// Asks nobody. Every call finds out by itself too, for whoever is blocked later.
    pub async fn is_blocked(&self) -> bool {
        let known = self.desk.known_agent(&self.caller).await;
        matches!(known, Err(BrokerError::Blocked))
    }

    fn wait_for_sheet(&self, ends: SheetEnds) {
        *self.sheet.lock().unwrap_or_else(PoisonError::into_inner) = Some(ends);
    }
}

impl Desk {
    pub(super) fn put_aside(&self, consent: ConsentId) {
        self.consents.put_aside((consent, self.clock.now()));
    }

    /// `None` for one that nobody let in. Asks nobody.
    pub(super) async fn known_agent(&self, caller: &Caller) -> Result<Option<Agent>, BrokerError> {
        let agents = self.trusted_agents().await?;
        let agent = find_agent(&agents, (&caller.identity, self.clock.now()));
        // Before the pause, which ends, while a blocked agent never has to come back.
        if agent.is_some_and(|agent| agent.blocked) {
            return Err(BrokerError::Blocked);
        }
        match self.agent_access().await? {
            AgentAccess::On => Ok(agent.cloned()),
            AgentAccess::Paused => Err(BrokerError::Paused),
        }
    }

    async fn watch_sheet(self: Arc<Self>, (consent, end): (Arc<PendingConsent>, End)) {
        let mut shown = self.consents.shown();
        let is_closed = |shown: &Option<Arc<PendingConsent>>| {
            shown.as_ref().is_none_or(|shown| shown.id != consent.id)
        };
        let end = tokio::select! {
            _ = shown.wait_for(is_closed) => return,
            () = end.closed() => SheetEnd::Left,
            () = until(&*self.clock, consent.expires_at) => SheetEnd::Expired,
        };
        let now = self.clock.now();
        self.consents.withdraw((consent.id, end, now));
    }

    pub(super) async fn decide_consent(
        self: Arc<Self>,
        ConsentAnswer { consent, verdict }: ConsentAnswer,
    ) -> Result<(), DecideError> {
        let now = self.clock.now();
        let consent = self.consents.answer((consent, now))?;
        // A task of its own, because the sheet would stay taken if the caller leaves.
        let saved = tokio::spawn(async move {
            let decided = match &verdict {
                ConsentVerdict::Connect { .. } => SheetEnd::Connected,
                ConsentVerdict::Block => SheetEnd::Blocked,
            };
            let saved = self.save_agent((&consent.caller, verdict, now)).await;
            let consents = &self.consents;
            match &saved {
                Ok(()) => consents.close((&mut consents.sheets(), decided, now)),
                Err(StoreError::ChangedMeanwhile) => consents.ask_again(now),
                Err(_) => consents.close((&mut consents.sheets(), SheetEnd::NotSaved, now)),
            }
            saved
        });
        Ok(saved.await.map_err(StoreError::from)??)
    }

    async fn save_agent(
        &self,
        (caller, verdict, now): (&Caller, ConsentVerdict, OffsetDateTime),
    ) -> Result<(), StoreError> {
        let agents = self.trusted_agents().await?;
        // An agent that was away for too long keeps its id, so its history stays its own.
        let earlier = agents
            .into_iter()
            .find(|agent| agent.identity == caller.identity);
        let agent = Agent {
            id: earlier
                .as_ref()
                .map_or_else(AgentId::generate, |agent| agent.id),
            name: caller.name.clone(),
            identity: caller.identity.clone(),
            signer: caller.signer.clone(),
            created_at: earlier.map_or(now, |agent| agent.created_at),
            last_used_at: now,
            blocked: verdict == ConsentVerdict::Block,
            connections: BTreeSet::new(),
        };
        match verdict {
            ConsentVerdict::Connect { connections } => self.agents.let_in(agent, connections).await,
            ConsentVerdict::Block => self.agents.save(agent).await,
        }
    }
}
