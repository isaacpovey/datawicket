use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_trait::async_trait;
use datawicket_core::{engine::EngineError, value::Value};
use datawicket_js::{HostCall, HostClass, HostError, HostObject, Reply};
use futures_util::StreamExt;
use mongodb::{
    bson::{RawDocumentBuf, doc},
    raw_batch_cursor::{RawBatch, RawBatchCursor},
};
use tokio::{sync::OwnedSemaphorePermit, time::Instant};

use super::{
    methods::{On, method},
    perform::{Answer, count, script_value},
    query::Query,
    run::{Admitted, Run, stop},
    target::Call,
};
use crate::error::malformed_answer;

/// A script can hold this much of one collection at once.
const ARRAY_BYTES: usize = 64 * 1024 * 1024;
/// Of a result without a limit on its size. The last document can make it larger.
const PART_BYTES: usize = 1024 * 1024;

/// Not a method, so a script cannot call it.
const NEXT_ITEM: &str = "next item";
const RESULT: &str = "result";

pub(super) static CURSOR: HostClass = HostClass {
    name: "Cursor",
    methods: &[
        method("sort", &["sort"]),
        method("limit", &["limit"]),
        method("skip", &["skip"]),
        method("project", &["projection"]),
        method("projection", &["projection"]),
        method("hint", &["hint"]),
        method("collation", &["collation"]),
        method("maxTimeMS", &["maxTimeMS"]),
        method("batchSize", &["batchSize"]),
        method("toArray", &[]),
        method("next", &[]),
        method("hasNext", &[]),
        method("count", &[]),
        method("explain", &["verbosity"]),
        method("close", &[]),
        method("pretty", &[]),
        method("size", &[]),
        method("itcount", &[]),
        method("comment", &[]),
        method("tailable", &[]),
        method("readPref", &[]),
        method("readConcern", &[]),
    ],
    member: None,
    next_item: Some(NEXT_ITEM),
    result: Some(RESULT),
};

/// What to use for a method that mongosh has and a script here does not. `None` for the others.
pub(super) fn instead_of(method: &str) -> Option<&'static str> {
    Some(match method {
        "size" | "itcount" => "Use count()",
        "comment" | "tailable" | "readPref" | "readConcern" => "",
        _ => return None,
    })
}

/// Shared by every reference that a chain such as `find().sort().limit()` makes.
#[derive(Clone)]
pub(super) struct Cursor {
    run: Arc<Run>,
    state: Arc<Mutex<State>>,
}

enum State {
    Waiting(Query),
    Reading(Box<Reading>),
    /// Somebody waits for the server. A script waits for each call before it makes the next, so
    /// a second reader never comes, and is refused if it does.
    InUse,
    /// Read to the end, closed, or failed.
    Finished,
    /// And its last part was given as the result.
    Shown,
}

struct Reading {
    index: usize,
    documents: VecDeque<RawDocumentBuf>,
    /// How many are part of the result.
    shown: usize,
    batches: RawBatchCursor,
    /// One of the cursors that a script may have open.
    _open: OwnedSemaphorePermit,
}

impl Cursor {
    pub(super) fn new(run: Arc<Run>, query: Query) -> Self {
        Self {
            run,
            state: Arc::new(Mutex::new(State::Waiting(query))),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives the state that was there.
    fn replace(&self, state: State) -> State {
        std::mem::replace(&mut *self.state(), state)
    }

    fn configure(&self, mut call: Call) -> Result<Reply, HostError> {
        match &mut *self.state() {
            State::Waiting(query) => {
                let room = self.run.room_for(&call)?;
                query.set(&mut call)?;
                query.room.merge(room);
            }
            State::Reading(_) | State::InUse | State::Finished | State::Shown => {
                return Err(already_read(call.method));
            }
        }
        Ok(self.itself())
    }

    fn itself(&self) -> Reply {
        Reply::Object(Arc::new(self.clone()))
    }

    /// A document that cannot be read ends the cursor, so that none is ever skipped.
    pub(super) async fn next(&self) -> Result<Option<Value>, HostError> {
        let Some(mut reading) = self.filled().await? else {
            return Ok(None);
        };
        let index = reading.index;
        let Some(document) = reading.documents.pop_front() else {
            return Ok(None);
        };
        let value = script_value((&*document).into());
        self.replace(match &value {
            Ok(_) => State::Reading(reading),
            Err(_) => State::Finished,
        });
        let value = value.inspect_err(|_| self.run.operations.failed(index))?;
        self.run.operations.returned(index, &value);
        Ok(Some(value))
    }

    /// Whether there is another document. Asks the server when none is left here.
    pub(super) async fn has_next(&self) -> Result<bool, HostError> {
        let reading = self.filled().await?;
        let has_next = reading.is_some();
        self.replace(reading.map_or(State::Finished, State::Reading));
        Ok(has_next)
    }

    /// Takes the cursor out with at least one document. Without one it is finished, and it is
    /// after an error too.
    async fn filled(&self) -> Result<Option<Box<Reading>>, HostError> {
        let filled = match self.replace(State::InUse) {
            State::Waiting(query) => self.open(query).await,
            State::Reading(reading) => Ok(Some(reading)),
            State::Finished | State::Shown => Ok(None),
            State::InUse => return Err(On("a cursor").wrong("is being read")),
        };
        let filled = match filled {
            Ok(Some(reading)) => self.read_on(reading).await,
            finished => finished,
        };
        if !matches!(filled, Ok(Some(_))) {
            self.replace(State::Finished);
        }
        filled
    }

    async fn read_on(&self, reading: Box<Reading>) -> Result<Option<Box<Reading>>, HostError> {
        let mut next = Some(reading);
        while let Some(reading) = next.take_if(|reading| reading.documents.is_empty()) {
            let turn = self.run.turn().await?;
            let run = Arc::clone(&self.run);
            let read = async move { reading.next_batch(&run, turn).await };
            let read = self.run.sent.spawn(read).await;
            next = read.unwrap_or(Err(stop(EngineError::Lost)))?;
        }
        Ok(next)
    }

    /// `None` when there is nothing to read.
    async fn open(&self, query: Query) -> Result<Option<Box<Reading>>, HostError> {
        let cursors = Arc::clone(&self.run.cursors);
        let Ok(open) = cursors.try_acquire_owned() else {
            return Err(
                On(query.method).wrong("opens too many cursors at once. Read or close some first")
            );
        };
        let request = query.request(query.method, query.command.clone());
        let admitted = self.run.admit(request).await?;
        let run = Arc::clone(&self.run);
        let opened = self.run.sent.spawn(async move {
            let Admitted {
                index,
                commands,
                route,
                turn,
                ..
            } = admitted;
            let started = Instant::now();
            let opened = match commands.into_iter().next() {
                Some(command) => run.open(&route, command).await,
                None => Err(stop(malformed_answer())),
            };
            run.operations.took(index, started.elapsed());
            let batches = opened.inspect_err(|_| run.operations.failed(index))?;
            let reading = Box::new(Reading {
                index,
                documents: VecDeque::new(),
                shown: 0,
                batches,
                _open: open,
            });
            // The first batch came with the answer
            reading.next_batch(&run, turn).await
        });
        opened.await.unwrap_or(Err(stop(EngineError::Lost)))
    }

    /// Everything that is left.
    async fn to_array(&self) -> Result<Vec<Value>, HostError> {
        let mut documents = Vec::new();
        let mut bytes = 0;
        while let Some(document) = self.next().await? {
            bytes += document.size();
            if bytes > ARRAY_BYTES {
                let what = "gets more than the 64 MiB that a script can hold. Use limit, read \
                            one at a time, or leave out toArray to export all of it";
                return Err(On("toArray").wrong(what));
            }
            documents.push(document);
        }
        Ok(documents)
    }

    /// What a script ends with.
    async fn result(&self) -> Result<Reply, HostError> {
        let limits = self.run.limits;
        let rows = usize::try_from(limits.rows.get()).unwrap_or(usize::MAX);
        if let State::Waiting(query) = &mut *self.state() {
            query.ask_for_no_more_than(rows);
        }
        match limits.bytes {
            Some(bytes) => {
                let bytes = usize::try_from(bytes.get()).unwrap_or(ARRAY_BYTES);
                let documents = self.first((rows, bytes)).await?;
                Ok(Reply::Value(Value::Array(documents)))
            }
            None => self.part(rows).await,
        }
    }

    /// The next documents, however many there are after them.
    async fn part(&self, rows: usize) -> Result<Reply, HostError> {
        if matches!(*self.state(), State::Shown) {
            return Ok(Reply::Undefined);
        }
        let mut documents = Vec::new();
        let mut bytes = 0;
        while bytes < PART_BYTES {
            let Some(document) = self.next_shown(rows).await? else {
                self.replace(State::Shown);
                break;
            };
            bytes += document.size();
            documents.push(document);
        }
        Ok(Reply::Part(documents))
    }

    /// `None` at the end, and once there are as many as may be shown.
    async fn next_shown(&self, rows: usize) -> Result<Option<Value>, HostError> {
        if !self.has_next().await? {
            return Ok(None);
        }
        let is_full = match &mut *self.state() {
            State::Reading(reading) if reading.shown < rows => {
                reading.shown += 1;
                false
            }
            State::Reading(_)
            | State::Waiting(_)
            | State::InUse
            | State::Finished
            | State::Shown => true,
        };
        if is_full {
            self.run.cut_short();
            self.close().await;
            return Ok(None);
        }
        self.next().await
    }

    /// The first documents, within the limits on their number and size.
    async fn first(&self, (rows, bytes): (usize, usize)) -> Result<Vec<Value>, HostError> {
        let mut documents: Vec<Value> = Vec::new();
        let mut room = bytes;
        while self.has_next().await? {
            if documents.len() == rows {
                self.run.cut_short();
                break;
            }
            let Some(document) = self.next().await? else {
                break;
            };
            let Some(left) = room.checked_sub(document.size()) else {
                self.run.cut_short();
                break;
            };
            room = left;
            documents.push(document);
        }
        self.close().await;
        Ok(documents)
    }

    async fn close(&self) {
        if let State::Reading(reading) = self.replace(State::Finished) {
            self.run.operations.done(reading.index).await;
        }
    }

    /// Like the driver of mongosh, this keeps to the cursor's `skip` and `limit`.
    async fn count(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let request =
            {
                let state = self.state();
                let State::Waiting(query) = &*state else {
                    return Err(already_read(call.method));
                };
                if !query.is_find() {
                    return Err(On(call.method).wrong("does not work here. Add a $count stage"));
                }
                let mut command = doc! { "count": &query.on };
                let fields = [
                    ("filter", "query"),
                    ("skip", "skip"),
                    ("limit", "limit"),
                    ("hint", "hint"),
                    ("collation", "collation"),
                    ("maxTimeMS", "maxTimeMS"),
                ];
                command.extend(fields.into_iter().filter_map(|(from, to)| {
                    Some((to.to_owned(), query.command.get(from)?.clone()))
                }));
                let mut request = query.request(call.method, command);
                request.source = format!("{}.{}", request.source, call.text);
                request
            };
        let counted = self.run.ask(request, |reply| {
            Ok(Answer::plain(super::writes::number(count(reply, "n"))))
        });
        counted.await
    }

    async fn explain(&self, mut call: Call) -> Result<Reply, HostError> {
        let arguments = &mut call.arguments;
        let verbosity = arguments.optional()?;
        arguments.end()?;
        let request = {
            let state = self.state();
            let State::Waiting(query) = &*state else {
                return Err(already_read(call.method));
            };
            let command = doc! {
                "explain": &query.command,
                "verbosity": verbosity.unwrap_or_else(|| "queryPlanner".into()),
            };
            let mut request = query.request(call.method, command);
            request.source = format!("{}.{}", request.source, call.text);
            request
        };
        let explained = self.run.ask(request, |reply| {
            script_value(reply.into()).map(Answer::plain)
        });
        explained.await
    }
}

impl Reading {
    /// `None` at the end, which is also the end of the operation.
    async fn next_batch(
        mut self: Box<Self>,
        run: &Run,
        turn: OwnedSemaphorePermit,
    ) -> Result<Option<Box<Self>>, HostError> {
        let started = Instant::now();
        let batches = &mut self.batches;
        let batch = run
            .unless_given_up(async { batches.next().await.transpose() })
            .await;
        drop(turn);
        run.operations.took(self.index, started.elapsed());
        let batch = batch.inspect_err(|_| run.operations.failed(self.index))?;
        let Some(batch) = batch else {
            run.operations.done(self.index).await;
            return Ok(None);
        };
        self.documents = documents(&batch).inspect_err(|_| run.operations.failed(self.index))?;
        Ok(Some(self))
    }
}

fn documents(batch: &RawBatch) -> Result<VecDeque<RawDocumentBuf>, HostError> {
    let malformed = || stop(malformed_answer());
    let documents = batch.doc_slices().or(Err(malformed()))?;
    documents
        .into_iter()
        .map(|document| Some(document.ok()?.as_document()?.to_owned()))
        .collect::<Option<_>>()
        .ok_or_else(malformed)
}

fn already_read(method: &str) -> HostError {
    On(method).wrong("comes too late, because the cursor is being read")
}

#[async_trait]
impl HostObject for Cursor {
    fn class(&self) -> &'static HostClass {
        &CURSOR
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        let array = |documents| Reply::Value(Value::Array(documents));
        match call.method {
            NEXT_ITEM => return Ok(self.next().await?.map_or(Reply::Undefined, Reply::Value)),
            RESULT => return self.result().await,
            _ => {}
        }
        let call = Call::of(call)?;
        match call.method {
            "sort" | "limit" | "skip" | "project" | "projection" | "hint" | "collation"
            | "maxTimeMS" | "batchSize" => self.configure(call),
            "count" => self.count(call).await,
            "explain" => self.explain(call).await,
            "toArray" | "next" | "hasNext" | "close" | "pretty" => {
                call.arguments.end()?;
                match call.method {
                    "toArray" => self.to_array().await.map(array),
                    "next" => Ok(Reply::Value(self.next().await?.unwrap_or(Value::Null))),
                    "hasNext" => self.has_next().await.map(Value::Bool).map(Reply::Value),
                    "close" => {
                        self.close().await;
                        Ok(Reply::Undefined)
                    }
                    _ => Ok(self.itself()),
                }
            }
            method => Err(On(method).unsupported(instead_of(method).unwrap_or_default())),
        }
    }
}
