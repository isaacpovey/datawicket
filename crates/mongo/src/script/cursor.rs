use std::{collections::VecDeque, sync::Arc};

use async_trait::async_trait;
use datawicket_core::{engine::EngineError, value::Value};
use datawicket_js::{HostCall, HostClass, HostError, HostObject, Reply};
use futures_util::StreamExt;
use mongodb::{
    bson::{Bson, Document, RawDocumentBuf, doc},
    raw_batch_cursor::{RawBatch, RawBatchCursor},
};
use tokio::{
    sync::{Mutex, OwnedSemaphorePermit},
    time::Instant,
};

use super::{
    arguments::wrong,
    methods::{method, unsupported},
    perform::{Answer, count, script_value},
    run::{Admitted, OnError, Request, Run, stop},
    target::Call,
};
use crate::error::malformed_answer;

/// A script can hold this much of one collection at once.
const ARRAY_BYTES: usize = 64 * 1024 * 1024;

/// Not a method, so a script cannot call it.
const NEXT_ITEM: &str = "next item";
const RESULT: &str = "result";

static CURSOR: HostClass = HostClass {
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

/// Shared by every reference that a chain such as `find().sort().limit()` makes.
#[derive(Clone)]
pub(super) struct Cursor {
    run: Arc<Run>,
    state: Arc<Mutex<State>>,
}

/// What a cursor will ask, until it is first read.
pub(super) struct Query {
    /// The collection, or the database when there is none.
    pub on: String,
    pub method: &'static str,
    pub source: String,
    pub database: String,
    pub command: Document,
}

enum State {
    Waiting(Query),
    Reading(Box<Reading>),
    /// Read to the end, closed, or failed.
    Finished,
}

struct Reading {
    index: usize,
    documents: VecDeque<RawDocumentBuf>,
    batches: RawBatchCursor,
    /// One of the cursors that a script may have open.
    _open: OwnedSemaphorePermit,
}

impl Query {
    fn is_find(&self) -> bool {
        self.command.contains_key("find")
    }

    /// The same question asked in another way.
    fn request(&self, method: &str, command: Document) -> Request {
        Request {
            summary: format!("{method} {}", self.on),
            source: self.source.clone(),
            database: self.database.clone(),
            commands: vec![command],
            on_error: OnError::Stop,
        }
    }

    fn set(&mut self, call: &mut Call) -> Result<(), HostError> {
        let arguments = &mut call.arguments;
        let value: Bson = match call.method {
            "sort" | "project" | "projection" | "collation" => arguments.document("it")?.into(),
            "hint" => arguments.required("an index")?,
            _ => arguments.whole_number("it")?.into(),
        };
        arguments.end()?;
        match call.method {
            "batchSize" if !self.is_find() => {
                self.command.insert("cursor", doc! { "batchSize": value });
            }
            "sort" | "limit" | "skip" | "project" | "projection" if !self.is_find() => {
                return Err(arguments.wrong("does not work here. Add a stage to the pipeline"));
            }
            "project" => {
                self.command.insert("projection", value);
            }
            name => {
                self.command.insert(name, value);
            }
        }
        self.source = format!("{}.{}", self.source, call.text);
        Ok(())
    }
}

impl Cursor {
    pub(super) fn new(run: Arc<Run>, query: Query) -> Self {
        Self {
            run,
            state: Arc::new(Mutex::new(State::Waiting(query))),
        }
    }

    async fn configure(&self, mut call: Call) -> Result<Reply, HostError> {
        match &mut *self.state.lock().await {
            State::Waiting(query) => query.set(&mut call)?,
            State::Reading(_) | State::Finished => return Err(already_read(call.method)),
        }
        Ok(self.itself())
    }

    fn itself(&self) -> Reply {
        Reply::Object(Arc::new(self.clone()))
    }

    pub(super) async fn next(&self) -> Result<Option<Value>, HostError> {
        let mut state = self.state.lock().await;
        self.fill(&mut state).await?;
        let State::Reading(reading) = &mut *state else {
            return Ok(None);
        };
        let Some(document) = reading.documents.pop_front() else {
            return Ok(None);
        };
        let value = script_value((&*document).into())?;
        self.run.operations.returned(reading.index, &value);
        Ok(Some(value))
    }

    /// Whether there is another document. Asks the server when none is left here.
    pub(super) async fn has_next(&self) -> Result<bool, HostError> {
        let mut state = self.state.lock().await;
        self.fill(&mut state).await?;
        Ok(matches!(&*state, State::Reading(_)))
    }

    /// Leaves the cursor reading with at least one document, or finished. A script that is
    /// stopped meanwhile leaves it finished too.
    async fn fill(&self, state: &mut State) -> Result<(), HostError> {
        let mut reading = match std::mem::replace(state, State::Finished) {
            State::Waiting(query) => self.open(query).await?,
            State::Reading(reading) => Some(reading),
            State::Finished => None,
        };
        while let Some(current) = reading {
            if !current.documents.is_empty() {
                *state = State::Reading(current);
                return Ok(());
            }
            let turn = self.run.turn().await?;
            let run = Arc::clone(&self.run);
            let read = self.run.sent.spawn(async move {
                let next = current.next_batch(&run).await;
                drop(turn);
                next
            });
            reading = read.await.unwrap_or(Err(stop(EngineError::Lost)))?;
        }
        Ok(())
    }

    /// `None` when there is nothing to read.
    async fn open(&self, query: Query) -> Result<Option<Box<Reading>>, HostError> {
        let cursors = Arc::clone(&self.run.cursors);
        let Ok(open) = cursors.try_acquire_owned() else {
            return Err(wrong(
                query.method,
                "opens too many cursors at once. Read or close some first",
            ));
        };
        let request = query.request(query.method, query.command.clone());
        let admitted = self.run.admit(request).await?;
        let run = Arc::clone(&self.run);
        let opened = self.run.sent.spawn(async move {
            let index = admitted.index;
            let started = Instant::now();
            let opened = open_on_server(&run, admitted).await;
            run.operations.took(index, started.elapsed());
            let batches = opened.inspect_err(|_| run.operations.failed(index))?;
            let reading = Box::new(Reading {
                index,
                documents: VecDeque::new(),
                batches,
                _open: open,
            });
            // The first batch came with the answer
            reading.next_batch(&run).await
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
                let what = "gets more than a script can hold. Use limit, or read one at a time";
                return Err(wrong("toArray", what));
            }
            documents.push(document);
        }
        Ok(documents)
    }

    /// The first rows, for a cursor that a script ends with.
    async fn result(&self) -> Result<Vec<Value>, HostError> {
        let limits = self.run.limits;
        let rows = usize::try_from(limits.rows.get()).unwrap_or(usize::MAX);
        let bytes = limits.bytes.map_or(ARRAY_BYTES, |bytes| {
            usize::try_from(bytes.get()).unwrap_or(ARRAY_BYTES)
        });
        self.ask_for_no_more_than(rows).await;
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

    /// One more says whether there are others.
    async fn ask_for_no_more_than(&self, rows: usize) {
        let batch = i32::try_from(rows.saturating_add(1)).unwrap_or(i32::MAX);
        if let State::Waiting(query) = &mut *self.state.lock().await {
            if !query.is_find() {
                query.command.insert("cursor", doc! { "batchSize": batch });
            } else if !query.command.contains_key("batchSize") {
                query.command.insert("batchSize", batch);
            }
        }
    }

    async fn close(&self) {
        let state = std::mem::replace(&mut *self.state.lock().await, State::Finished);
        if let State::Reading(reading) = state {
            self.run.operations.done(reading.index).await;
        }
    }

    /// Like the driver of mongosh, this keeps to the cursor's `skip` and `limit`.
    async fn count(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let request =
            {
                let state = self.state.lock().await;
                let State::Waiting(query) = &*state else {
                    return Err(already_read(call.method));
                };
                if !query.is_find() {
                    return Err(wrong(call.method, "does not work here. Add a $count stage"));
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
            let state = self.state.lock().await;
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

async fn open_on_server(run: &Run, admitted: Admitted) -> Result<RawBatchCursor, HostError> {
    let Admitted {
        commands,
        route,
        turn: _turn,
        ..
    } = admitted;
    match commands.into_iter().next() {
        Some(command) => run.open(&route, command).await,
        None => Err(stop(malformed_answer())),
    }
}

impl Reading {
    /// `None` at the end, which is also the end of the operation.
    async fn next_batch(mut self: Box<Self>, run: &Run) -> Result<Option<Box<Self>>, HostError> {
        let started = Instant::now();
        let batches = &mut self.batches;
        let batch = run
            .unless_given_up(async { batches.next().await.transpose() })
            .await;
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
    wrong(method, "comes too late, because the cursor is being read")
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
            RESULT => return self.result().await.map(array),
            _ => {}
        }
        let call = Call::of(call)?;
        match call.method {
            "sort" | "limit" | "skip" | "project" | "projection" | "hint" | "collation"
            | "maxTimeMS" | "batchSize" => self.configure(call).await,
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
            "size" | "itcount" => Err(unsupported(call.method, "Use count()")),
            method => Err(unsupported(method, "")),
        }
    }
}
