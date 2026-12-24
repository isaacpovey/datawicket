use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::{
    agent::AgentIdentity,
    connection::{AgentId, ConnectionId, RequestId},
};
use time::{Duration, OffsetDateTime};
use tokio::{
    sync::watch,
    time::{Instant, timeout_at},
};

use super::{
    error::{BrokerError, DecideError},
    outcome::Outcome,
    question::{Answer, OperationPreview, PendingApproval, QuestionId, Ruling},
};

const MOST_ACTIVE: usize = 4;
/// Counts the active ones too, because each of those can come to wait.
const MOST_UNFINISHED: usize = 10;
/// Of the calls that ask for a result.
const MOST_WAITING_CALLS: usize = 10;
pub(super) const RESULT_KEPT_FOR: Duration = Duration::minutes(10);
const RESULTS_KEPT_BYTES: usize = 50 * 1024 * 1024;

/// Every request that is not over, and the results that are still kept. Only in memory, so
/// nothing on disk can approve one.
pub(super) struct Requests {
    table: Mutex<Table>,
    waiting: watch::Sender<Vec<Arc<PendingApproval>>>,
}

#[derive(Default)]
struct Table {
    /// Ordered by when they came in.
    entries: BTreeMap<RequestId, Entry>,
    /// Never zero.
    calls: HashMap<(AgentIdentity, Call), usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Call {
    /// Counts as a request that runs, also before it is known who calls.
    Active,
    ForResult,
}

struct Entry {
    identity: AgentIdentity,
    asker: Asker,
    stage: Stage,
    /// How it ended. Also announces every other step. Whoever waits gets it from here, so it
    /// reaches them even when it is not kept.
    outcome: watch::Sender<Option<Outcome>>,
    audience: Audience,
}

pub(super) type Ended = watch::Receiver<Option<Outcome>>;

enum Stage {
    /// Being checked, running, or having its end written down.
    Active,
    Waiting(Arc<PendingApproval>),
    Finished {
        size: usize,
        at: OffsetDateTime,
    },
}

/// Who may ask for the result.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Audience {
    /// Only the call that sent it, so it is not kept once that has it.
    Caller,
    /// The call ended without it, or the person was asked about it.
    Anyone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Asker {
    pub agent: AgentId,
    pub connection: ConnectionId,
}

/// Counts until it is dropped.
pub(super) struct CountedCall<'a> {
    requests: &'a Requests,
    of: (AgentIdentity, Call),
    is_request: bool,
}

impl Requests {
    pub(super) fn new() -> Self {
        Self {
            table: Mutex::default(),
            waiting: watch::Sender::new(vec![]),
        }
    }

    pub(super) fn waiting(&self) -> watch::Receiver<Vec<Arc<PendingApproval>>> {
        self.waiting.subscribe()
    }

    /// Reads nothing that is saved, so that a call over the limit costs nothing.
    pub(super) fn begin_call(
        &self,
        (identity, call): (&AgentIdentity, Call),
    ) -> Result<CountedCall<'_>, BrokerError> {
        let mut table = self.table();
        match call {
            Call::Active => table.has_room_for(identity)?,
            Call::ForResult if table.calls((identity, call)) >= MOST_WAITING_CALLS => {
                return Err(BrokerError::TooManyWaiting);
            }
            Call::ForResult => {}
        }
        let of = (identity.clone(), call);
        *table.calls.entry(of.clone()).or_default() += 1;
        Ok(CountedCall {
            requests: self,
            of,
            is_request: false,
        })
    }

    pub(super) fn asker(&self, id: RequestId) -> Option<Asker> {
        self.table().entries.get(&id).map(|entry| entry.asker)
    }

    pub(super) fn ask(&self, question: Arc<PendingApproval>) {
        let id = question.request.id;
        self.step((&mut self.table(), id), |entry| match entry.stage {
            Stage::Active => {
                entry.audience = Audience::Anyone;
                entry.stage = Stage::Waiting(question);
                Some(())
            }
            Stage::Waiting(_) | Stage::Finished { .. } => None,
        });
    }

    pub(super) fn show_preview(
        &self,
        (question, index, preview): (&PendingApproval, usize, OperationPreview),
    ) {
        self.step((&mut self.table(), question.request.id), |entry| {
            let open = Arc::make_mut(entry.open_question(question.id)?);
            open.show((index, preview))
        });
    }

    pub(super) fn mark_out_of_date(&self, question: &PendingApproval) {
        self.step((&mut self.table(), question.request.id), |entry| {
            Arc::make_mut(entry.open_question(question.id)?).mark_out_of_date();
            Some(())
        });
    }

    /// Works once for each question. It is not waiting any more from here on.
    pub(super) fn answer(
        &self,
        (answer, now): (Answer, OffsetDateTime),
    ) -> Result<(Arc<PendingApproval>, Ruling), DecideError> {
        let mut table = self.table();
        let question = table.waiting(answer.question);
        let question = question.ok_or(DecideError::NotWaiting)?;
        let ruling = question.ruling((answer.verdict, now))?;
        match ruling {
            // A person can approve faster than the runs end.
            Ruling::Run | Ruling::RunAndGrant
                if table.active(&question.request.caller.identity) >= MOST_ACTIVE =>
            {
                return Err(DecideError::TooManyRunning);
            }
            Ruling::Run | Ruling::RunAndGrant | Ruling::Reject { .. } | Ruling::Expire => {}
        }
        let id = question.request.id;
        self.step((&mut table, id), |entry| entry.take(question.id));
        Ok((question, ruling))
    }

    /// `None` when somebody else did, or answered it.
    pub(super) fn take(&self, question: &PendingApproval) -> Option<()> {
        let id = question.request.id;
        self.step((&mut self.table(), id), |entry| entry.take(question.id))
    }

    /// Gives something that ends once nobody keeps the result any more. `None` when it is not
    /// kept, or was over already.
    pub(super) fn finish(
        &self,
        (id, outcome, at): (RequestId, Outcome, OffsetDateTime),
    ) -> Option<Ended> {
        let mut table = self.table();
        let entry = table.entries.get_mut(&id)?;
        match entry.stage {
            Stage::Active => {}
            Stage::Waiting(_) | Stage::Finished { .. } => return None,
        }
        let size = outcome.size();
        entry.stage = Stage::Finished { size, at };
        entry.outcome.send_replace(Some(outcome));
        let ended = entry.outcome.subscribe();
        match entry.audience {
            Audience::Caller => {
                table.entries.remove(&id);
                None
            }
            Audience::Anyone => {
                table.drop_oldest_results();
                Some(ended)
            }
        }
    }

    /// Every change to a question goes through here. `None` when there was nothing to change.
    fn step<T>(
        &self,
        (table, id): (&mut Table, RequestId),
        change: impl FnOnce(&mut Entry) -> Option<T>,
    ) -> Option<T> {
        let entry = table.entries.get_mut(&id)?;
        let changed = change(entry)?;
        entry.outcome.send_modify(|_| {});
        self.show_waiting(table);
        Some(changed)
    }

    /// Resolves when this question is no longer open.
    pub(super) async fn answered(&self, question: &PendingApproval) {
        let id = question.request.id;
        let Some(mut steps) = self.ended(id) else {
            return;
        };
        while self.asks((id, question.id)) {
            // An error means the request is gone, which the next look finds out.
            steps.changed().await.unwrap_or(());
        }
    }

    /// Until `deadline`, or for as long as it takes. `None` when there is no such request.
    pub(super) async fn wait(
        &self,
        (id, deadline): (RequestId, Option<Instant>),
    ) -> Option<Outcome> {
        let ended = self.ended(id)?;
        self.wait_for((id, ended, deadline)).await
    }

    /// The same for one that may be over and forgotten by now.
    pub(super) async fn wait_for(
        &self,
        (id, mut ended, deadline): (RequestId, Ended, Option<Instant>),
    ) -> Option<Outcome> {
        let end = async { ended.wait_for(Option::is_some).await.map(drop) };
        // Being unfinished by then is an answer too, and so is being gone.
        match deadline {
            Some(deadline) => drop(timeout_at(deadline, end).await),
            None => drop(end.await),
        }
        let mut table = self.table();
        if let Some(outcome) = &*ended.borrow() {
            return Some(outcome.clone());
        }
        let entry = table.entries.get_mut(&id)?;
        entry.audience = Audience::Anyone;
        match &entry.stage {
            Stage::Active => Some(Outcome::Running { request: id }),
            Stage::Waiting(question) => Some(Outcome::Pending {
                request: id,
                expires_at: question.expires_at,
            }),
            Stage::Finished { .. } => None,
        }
    }

    fn ended(&self, id: RequestId) -> Option<Ended> {
        let table = self.table();
        let entry = table.entries.get(&id)?;
        Some(entry.outcome.subscribe())
    }

    fn asks(&self, (id, question): (RequestId, QuestionId)) -> bool {
        let table = self.table();
        let asked = table.entries.get(&id).and_then(Entry::question);
        asked.is_some_and(|asked| asked.id == question)
    }

    pub(super) fn drop_results_before(&self, oldest: OffsetDateTime) {
        self.table()
            .entries
            .retain(|_, entry| !matches!(entry.stage, Stage::Finished { at, .. } if at <= oldest));
    }

    fn show_waiting(&self, table: &Table) {
        let waiting = table.entries.values().filter_map(Entry::question);
        self.waiting.send_if_modified(|shown| {
            let is_shown = shown.len() == waiting.clone().count()
                && shown
                    .iter()
                    .zip(waiting.clone())
                    .all(|(a, b)| Arc::ptr_eq(a, b));
            if !is_shown {
                *shown = waiting.cloned().collect();
            }
            !is_shown
        });
    }

    /// Nothing in here can be left half changed by a panic.
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Entry {
    fn question(&self) -> Option<&Arc<PendingApproval>> {
        match &self.stage {
            Stage::Waiting(question) => Some(question),
            Stage::Active | Stage::Finished { .. } => None,
        }
    }

    fn open_question(&mut self, id: QuestionId) -> Option<&mut Arc<PendingApproval>> {
        match &mut self.stage {
            Stage::Waiting(question) if question.id == id => Some(question),
            Stage::Active | Stage::Waiting(_) | Stage::Finished { .. } => None,
        }
    }

    fn take(&mut self, id: QuestionId) -> Option<()> {
        self.open_question(id)?;
        self.stage = Stage::Active;
        Some(())
    }
}

impl Table {
    fn calls(&self, (identity, call): (&AgentIdentity, Call)) -> usize {
        let calls = self.calls.get(&(identity.clone(), call));
        calls.copied().unwrap_or(0)
    }

    fn active(&self, identity: &AgentIdentity) -> usize {
        let requests = self
            .entries
            .values()
            .filter(|entry| entry.identity == *identity && matches!(entry.stage, Stage::Active));
        requests.count() + self.calls((identity, Call::Active))
    }

    fn end_call(&mut self, of: &(AgentIdentity, Call)) {
        let Some(calls) = self.calls.get_mut(of) else {
            return;
        };
        *calls -= 1;
        if *calls == 0 {
            self.calls.remove(of);
        }
    }

    fn has_room_for(&self, identity: &AgentIdentity) -> Result<(), BrokerError> {
        let active = self.active(identity);
        if active >= MOST_ACTIVE {
            return Err(BrokerError::TooManyRunning);
        }
        let waiting = self
            .entries
            .values()
            .filter(|entry| entry.identity == *identity && entry.question().is_some());
        if active + waiting.count() >= MOST_UNFINISHED {
            return Err(BrokerError::TooManyWaiting);
        }
        Ok(())
    }

    fn waiting(&self, id: QuestionId) -> Option<Arc<PendingApproval>> {
        let mut questions = self.entries.values().filter_map(Entry::question);
        questions.find(|question| question.id == id).cloned()
    }

    fn drop_oldest_results(&mut self) {
        let mut results: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| match entry.stage {
                Stage::Finished { size, at, .. } => Some((at, *id, size)),
                Stage::Active | Stage::Waiting(_) => None,
            })
            .collect();
        results.sort_unstable();
        let mut kept = 0;
        for (_, id, size) in results.into_iter().rev() {
            kept += size;
            if kept > RESULTS_KEPT_BYTES {
                self.entries.remove(&id);
            }
        }
    }
}

impl CountedCall<'_> {
    /// It keeps its place, now as a request. Only for [`Call::Active`].
    pub(super) fn into_request(mut self, asker: Asker) -> (RequestId, Ended) {
        let mut table = self.requests.table();
        let id = RequestId::generate();
        let (outcome, ended) = watch::channel(None);
        let entry = Entry {
            identity: self.of.0.clone(),
            asker,
            stage: Stage::Active,
            outcome,
            audience: Audience::Caller,
        };
        table.end_call(&self.of);
        table.entries.insert(id, entry);
        self.is_request = true;
        (id, ended)
    }
}

impl Drop for CountedCall<'_> {
    fn drop(&mut self) {
        if !self.is_request {
            self.requests.table().end_call(&self.of);
        }
    }
}

#[cfg(test)]
impl Requests {
    pub(super) fn ids(&self) -> Vec<RequestId> {
        self.table().entries.keys().copied().collect()
    }

    pub(super) fn callers(&self) -> usize {
        self.table().calls.len()
    }
}
