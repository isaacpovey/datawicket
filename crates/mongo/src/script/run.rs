use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use datawicket_core::{
    engine::{EngineError, Gate, Limits, Refusal},
    operation::{Operation, Risk},
};
use datawicket_js::HostError;
use mongodb::{
    Client,
    action::Action,
    bson::{Bson, Document, RawDocumentBuf, serialize_to_bson},
    options::SelectionCriteria,
    raw_batch_cursor::RawBatchCursor,
};
use tokio::{
    select,
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

use super::{
    label::{Label, label},
    methods::On,
    operations::Operations,
    raw_cursors::RawCursors,
    target::Call,
};
use crate::{
    catalog::{Call as CatalogCall, javascript_in_any},
    error::Failures,
};

/// The script is stopped first, and what it runs is killed. The server's own limit is for when
/// it cannot be told.
const SERVER_GRACE: Duration = Duration::from_secs(1);
/// Each open cursor holds up to one batch of documents, which can be 16 MB.
const MAX_OPEN_CURSORS: usize = 20;
/// What the cursors that nobody read yet may take together, with their filters and sources.
const WAITING_BYTES: usize = 64 * 1024 * 1024;
/// More than a cursor takes apart from its arguments, because the names in it have a limit.
const CURSOR_BYTES: usize = 4 * 1024;

/// What every object of one script shares.
pub(super) struct Run {
    pub client: Client,
    pub reads: Option<SelectionCriteria>,
    pub failures: Arc<Failures>,
    /// The comment on every command of this run, by which the server's work can be found.
    pub id: String,
    /// What `db` means in the script.
    pub default_database: Arc<str>,
    pub gate: Arc<dyn Gate>,
    pub read_only: bool,
    pub limits: Limits,
    pub deadline: Instant,
    pub operations: Operations,
    /// Scripts share the client's few connections with everything else.
    pub turns: Arc<Semaphore>,
    pub cursors: Arc<Semaphore>,
    pub raw_cursors: RawCursors,
    /// Bytes left for cursors that wait to be read.
    pub waiting: Arc<Semaphore>,
    /// Commands on their way. They outlive the script, which can stop at any time.
    pub sent: TaskTracker,
    /// Cancelled when the server did not end them in time, or a connection broke before the answer.
    pub given_up: CancellationToken,
    /// A result was cut short.
    pub truncated: AtomicBool,
}

/// One thing a script asks for. Large ones take several commands.
pub(super) struct Request {
    /// The method and what it is called on, such as `find carts`.
    pub summary: String,
    pub source: String,
    pub database: String,
    pub commands: Vec<Document>,
    pub on_error: OnError,
}

/// What a failed write means for the commands after it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OnError {
    Stop,
    GoOn,
}

/// An operation that may be sent.
pub(super) struct Admitted {
    pub index: usize,
    pub commands: Vec<Document>,
    pub on_error: OnError,
    pub route: Route,
    pub turn: OwnedSemaphorePermit,
}

/// Where commands go.
#[derive(Clone)]
pub(super) struct Route {
    pub database: String,
    /// `None` is the primary, which is the only one that can write.
    servers: Option<SelectionCriteria>,
}

pub(super) fn open_cursors() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(MAX_OPEN_CURSORS))
}

pub(super) fn waiting_bytes() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(WAITING_BYTES))
}

pub(super) fn run_id() -> String {
    format!("datawicket {}", Uuid::now_v7())
}

impl Run {
    /// Labels exactly what would be sent and asks the gate.
    pub(super) async fn admit(&self, mut request: Request) -> Result<Admitted, HostError> {
        for command in &mut request.commands {
            self.mark(command)?;
        }
        let turn = self.turn().await?;
        let labels = request.commands.iter();
        let label = Label::of_all(labels.map(|command| label(&request.database, command)));
        let views = self.views(&label).await?;
        let label = label.and(views);
        let risk = label.risk;
        let operation = Operation {
            summary: request.summary,
            source: request.source,
            risk,
            objects: label.objects,
            traits: label.traits,
        };
        self.gate.admit(&operation).await.map_err(stop)?;
        self.may_send()?;
        let servers = match risk {
            Risk::Read => self.reads.clone(),
            Risk::Change | Risk::High if self.read_only => return Err(stop(Refusal::Denied)),
            Risk::Change | Risk::High => None,
        };
        Ok(Admitted {
            index: self.operations.start(operation).await?,
            commands: request.commands,
            on_error: request.on_error,
            route: Route {
                database: request.database,
                servers,
            },
            turn,
        })
    }

    /// What the views that a command reads add to its label. The server runs their pipelines.
    async fn views(&self, label: &Label) -> Result<Label, HostError> {
        let call = CatalogCall::on((self.client.clone(), self.reads.clone()));
        let found = javascript_in_any(call.reader(), &label.reads).await;
        let found = found.map_err(|error| stop(error.explain(&self.failures)))?;
        Ok(Label::of_reading(found))
    }

    pub(super) async fn turn(&self) -> Result<OwnedSemaphorePermit, HostError> {
        let turns = Arc::clone(&self.turns);
        turns.acquire_owned().await.or(Err(stop(EngineError::Lost)))
    }

    /// Room for a new cursor that waits to be read. Dropping it gives the room back.
    pub(super) fn room_for_cursor(&self, call: &Call) -> Result<OwnedSemaphorePermit, HostError> {
        self.room(call.method, CURSOR_BYTES + call.size)
    }

    /// Room for another call on a cursor that waits.
    pub(super) fn room_for(&self, call: &Call) -> Result<OwnedSemaphorePermit, HostError> {
        self.room(call.method, call.size)
    }

    fn room(&self, method: &str, bytes: usize) -> Result<OwnedSemaphorePermit, HostError> {
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        let room = Arc::clone(&self.waiting).try_acquire_many_owned(bytes);
        room.or(Err(On(method).wrong(
            "needs too much memory for cursors that are not read. Read or close some first",
        )))
    }

    /// Says whose command this is and how long it may take.
    fn mark(&self, command: &mut Document) -> Result<(), HostError> {
        if command.contains_key("comment") {
            let what = "cannot have a comment, because DataWicket finds the script's work by it";
            return Err(On("a command").wrong(what));
        }
        if command.get("writeConcern").is_some_and(is_unanswered) {
            return Err(On("a command").wrong("has to wait for the server's answer"));
        }
        let left = self.deadline.saturating_duration_since(Instant::now()) + SERVER_GRACE;
        let left = i64::try_from(left.as_millis()).unwrap_or(i64::MAX);
        let limit = match command.get("maxTimeMS").map(whole_number) {
            Some(Some(asked)) if asked > 0 => asked.min(left),
            Some(Some(0)) | None => left,
            Some(_) => return Err(On("maxTimeMS").wrong("needs a whole number from 0")),
        };
        command.insert("comment", &self.id);
        // Ordinary getMore inherits its cursor's deadline. Only awaitData accepts an explicit limit.
        if !self.raw_cursors.continues(command) || command.contains_key("maxTimeMS") {
            command.insert("maxTimeMS", limit);
        }
        Ok(())
    }

    pub(super) async fn send(
        &self,
        route: &Route,
        command: Document,
    ) -> Result<RawDocumentBuf, HostError> {
        self.may_send()?;
        let database = self.client.database(&route.database);
        let servers = self
            .raw_cursors
            .issuer(&command)?
            .or_else(|| route.servers.clone());
        let mut session = self.cursor_session(&command).await?;
        let answer = database
            .run_command(command)
            .optional(session.as_mut(), |run, session| run.session(session))
            .optional(servers, |run, servers| run.selection_criteria(servers))
            .as_raw();
        let result = self.unless_given_up(answer).await;
        if session.is_some() {
            *self.raw_cursors.session() = session;
        }
        result
    }

    pub(super) async fn open(
        &self,
        route: &Route,
        command: Document,
    ) -> Result<RawBatchCursor, HostError> {
        self.may_send()?;
        let database = self.client.database(&route.database);
        let cursor = database
            .run_cursor_command(command)
            .comment(self.id.clone())
            .optional(route.servers.clone(), |run, servers| {
                run.selection_criteria(servers)
            })
            .batch();
        self.unless_given_up(cursor).await
    }

    /// To ask right before anything is sent. A run ends when it is cancelled or its time is up,
    /// and also when its script does. The script may only be told a moment later.
    fn may_send(&self) -> Result<(), HostError> {
        if self.operations.is_cancelled() || self.sent.is_closed() {
            return Err(stop(EngineError::Cancelled));
        }
        if Instant::now() >= self.deadline {
            return Err(stop(EngineError::TimedOut(self.limits.time)));
        }
        Ok(())
    }

    pub(super) async fn unless_given_up<T>(
        &self,
        answer: impl Future<Output = Result<T, mongodb::error::Error>>,
    ) -> Result<T, HostError> {
        select! {
            biased;
            () = self.given_up.cancelled() => Err(stop(EngineError::Cancelled)),
            answer = answer => answer.map_err(|error| {
                let error = self.failures.explain_command(&error);
                if error == EngineError::Lost {
                    self.given_up.cancel();
                }
                for_script(error)
            }),
        }
    }

    pub(super) fn cut_short(&self) {
        self.truncated.store(true, Ordering::Relaxed);
    }

    /// What the connection asks of every write, unless the script asks for something else.
    pub(super) fn write_concern(&self) -> Result<Option<Bson>, HostError> {
        let concern = self.client.write_concern().map(serialize_to_bson);
        concern
            .transpose()
            .map_err(|error| for_script(self.failures.explain(&error.into())))
    }
}

/// A script may catch what the server says about its command, but not a lost connection.
fn for_script(error: EngineError) -> HostError {
    if let EngineError::Query { message, .. } = error {
        return HostError::Throw(message);
    }
    HostError::Stop(error)
}

pub(super) fn stop(reason: impl Into<EngineError>) -> HostError {
    HostError::Stop(reason.into())
}

fn whole_number(number: &Bson) -> Option<i64> {
    number.as_i64().or(number.as_i32().map(i64::from))
}

/// Whether a write concern asks the server not to say how a write went.
pub(crate) fn is_unanswered(concern: &Bson) -> bool {
    let servers = concern.as_document().and_then(|concern| concern.get("w"));
    servers.is_some_and(|servers| whole_number(servers) == Some(0) || servers.as_f64() == Some(0.0))
}
