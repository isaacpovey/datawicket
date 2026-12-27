//! Runs mongosh-style JavaScript. Each thing a script asks of the server becomes one operation,
//! which is labelled from the command that is sent and passes the gate first.

mod arguments;
mod bulk;
mod collection;
mod cursor;
mod database;
mod events;
mod ids;
mod kill;
mod label;
mod methods;
mod operations;
mod perform;
mod prepare;
mod query;
mod raw_cursors;
mod results;
mod run;
mod schema;
mod script_object;
mod statements;
mod target;
mod types;
mod writes;

use std::sync::{Arc, atomic::Ordering};

use datawicket_core::engine::{EngineError, RunEvent, RunHandle, RunRequest, RunSummary, Stop};
use datawicket_js::{Global, ScriptError, ScriptEvent, ScriptRequest};
use mongodb::{Client, options::SelectionCriteria};
use tokio::{
    select,
    sync::{
        Semaphore,
        mpsc::{self, Receiver, Sender},
    },
    time::Instant,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub use label::known_operators;
pub(crate) use label::{
    Label, READS_COLLECTION, filter_label, label, may_match_others, only_reads,
};
pub(crate) use perform::{count, write_error};
pub(crate) use prepare::prepare;
pub(crate) use run::is_unanswered;
pub use script_object::ScriptObject;
pub(crate) use statements::Reach;

use crate::error::Failures;
use database::{Database, can_be_chosen};
use events::{EVENT_BUFFER, Events};
use kill::OnServer;
use operations::Operations;
use raw_cursors::RawCursors;
pub(crate) use raw_cursors::checked_out;
use results::Results;
use run::{Run, open_cursors, run_id, waiting_bytes};
use types::Types;

/// How many of the client's connections scripts may use at once. The rest are for the catalog,
/// pages, and ending scripts.
const TURNS: usize = 3;

/// What the scripts of one session share.
pub(crate) struct Scripts {
    /// What `db` means.
    default_database: Arc<str>,
    turns: Arc<Semaphore>,
}

/// The connection a script runs on.
pub(crate) struct Connected {
    pub client: Client,
    pub reads: Option<SelectionCriteria>,
    pub failures: Arc<Failures>,
    pub closed: CancellationToken,
}

impl Scripts {
    pub(crate) fn default_database(&self) -> &str {
        &self.default_database
    }

    pub(crate) fn on(default_database: &str) -> Self {
        Self {
            default_database: default_database.into(),
            turns: Arc::new(Semaphore::new(TURNS)),
        }
    }

    /// The database a request starts out in.
    pub(crate) fn database_of(&self, chosen: Option<String>) -> Result<Arc<str>, EngineError> {
        match chosen {
            None => Ok(Arc::clone(&self.default_database)),
            Some(name) if can_be_chosen(&name) => Ok(name.into()),
            Some(_) => Err(EngineError::Unsupported(
                "a database with this name".to_owned(),
            )),
        }
    }

    pub(crate) fn run(
        &self,
        connected: Connected,
        request: RunRequest,
    ) -> Result<RunHandle, EngineError> {
        let default_database = self.database_of(request.database)?;
        let (sender, receiver) = mpsc::channel(EVENT_BUFFER);
        let cancel = request.cancel.child_token();
        let events = Arc::new(Events::to(sender.clone(), cancel.clone()));
        let cursors = open_cursors();
        let run = Run {
            client: connected.client,
            reads: connected.reads,
            failures: connected.failures,
            id: run_id(),
            default_database,
            gate: request.gate,
            read_only: request.read_only,
            limits: request.limits,
            deadline: Instant::now() + request.limits.time,
            operations: Operations::reporting_to(Arc::clone(&events), request.limits),
            turns: Arc::clone(&self.turns),
            raw_cursors: RawCursors::sharing(Arc::clone(&cursors)),
            cursors,
            waiting: waiting_bytes(),
            sent: TaskTracker::new(),
            given_up: CancellationToken::new(),
            truncated: false.into(),
        };
        let script = Script {
            run: Arc::new(run),
            source: request.source,
            cancel,
            closed: connected.closed,
            events,
        };
        tokio::spawn(script.conduct(sender));
        Ok(RunHandle { events: receiver })
    }
}

struct Script {
    run: Arc<Run>,
    source: String,
    cancel: CancellationToken,
    /// The session's.
    closed: CancellationToken,
    events: Arc<Events>,
}

impl Script {
    async fn conduct(self, sender: Sender<RunEvent>) {
        // Reserved first, so a full channel cannot hold back the last event
        let Ok(last_event) = sender.clone().reserve_owned().await else {
            return;
        };
        let started = Instant::now();
        let mut results = Results::within(self.run.limits);
        let script = datawicket_js::run(ScriptRequest {
            source: self.source.clone(),
            globals: self.globals(),
            time_limit: self.run.limits.time,
            cancel: self.cancel.clone(),
        });
        let relay = Relay {
            script,
            events: &self.events,
            results: &mut results,
        };
        let outcome = select! {
            outcome = relay.until_finished() => outcome,
            never = self.watch(&sender) => never,
        };
        let on_server = self.run.end_on_server().await;
        self.run.close_raw_cursors().await;
        self.run.operations.close_all().await;
        let outcome = match outcome {
            Ok(()) if self.events.is_incomplete() => Err(ScriptError::Cancelled),
            outcome => outcome,
        };
        let outcome = outcome.map_err(|error| explain((error, &self.closed)));
        let outcome = conclude((on_server, outcome));
        last_event.send(RunEvent::Finished(outcome.map(|()| RunSummary {
            returned: results.returned,
            truncated: results.truncated || self.run.truncated.load(Ordering::Relaxed),
            took: started.elapsed(),
        })));
    }

    fn globals(&self) -> Vec<Global> {
        let database = Database {
            run: Arc::clone(&self.run),
            name: self.run.default_database.to_string(),
        };
        vec![
            Global::Object {
                name: "db",
                object: Arc::new(database),
            },
            Global::Functions(Arc::new(Types)),
        ]
    }

    /// Cancels the script when nobody reads its events, or its connection is closed.
    async fn watch<T>(&self, sender: &Sender<RunEvent>) -> T {
        select! {
            () = sender.closed() => {}
            () = self.closed.cancelled() => {}
        }
        self.cancel.cancel();
        std::future::pending().await
    }
}

fn explain((error, closed): (ScriptError, &CancellationToken)) -> EngineError {
    let query = |position: Option<usize>| {
        move |message: String| EngineError::Query {
            message,
            code: None,
            position,
        }
    };
    match error {
        ScriptError::Thrown { message, position } => query(position.map(|at| at.offset))(message),
        ScriptError::NeverSettles
        | ScriptError::OutOfMemory
        | ScriptError::SourceTooLong
        | ScriptError::TooMuchOutput => query(None)(error.to_string()),
        ScriptError::TooManyScripts | ScriptError::EngineFailed | ScriptError::NotStarted(_) => {
            EngineError::Driver(error.to_string())
        }
        ScriptError::Cancelled | ScriptError::StoppedByHost(EngineError::Cancelled) => {
            match closed.is_cancelled() {
                true => EngineError::Lost,
                false => EngineError::Cancelled,
            }
        }
        ScriptError::TimedOut(limit) => EngineError::TimedOut(limit),
        ScriptError::StoppedByHost(error) => error,
    }
}

/// What is known of a run once its script and its work on the server were ended.
fn conclude((on_server, outcome): (OnServer, Result<(), EngineError>)) -> Result<(), EngineError> {
    match (on_server, outcome) {
        (OnServer::Ended, outcome) => outcome,
        (OnServer::MayGoOn, Err(EngineError::Cancelled)) => {
            Err(EngineError::StopUnconfirmed(Stop::Cancelled))
        }
        (OnServer::MayGoOn, Err(EngineError::TimedOut(limit))) => {
            Err(EngineError::StopUnconfirmed(Stop::TimedOut(limit)))
        }
        (OnServer::MayGoOn, _) => Err(EngineError::Lost),
    }
}

/// Passes on what the script shows.
struct Relay<'a> {
    script: Receiver<ScriptEvent>,
    events: &'a Events,
    results: &'a mut Results,
}

impl Relay<'_> {
    async fn until_finished(mut self) -> Result<(), ScriptError> {
        while let Some(event) = self.script.recv().await {
            let shown = match event {
                ScriptEvent::Print(text) => self.results.print(text),
                ScriptEvent::Result { label, value } => self.results.result(label, value),
                ScriptEvent::MoreItems(items) => {
                    let more = self.results.more(items);
                    self.events.tell_alone(more).await;
                    continue;
                }
                ScriptEvent::Finished(outcome) => return outcome,
            };
            if let Some(shown) = shown {
                self.events.tell(shown).await;
            }
        }
        Err(ScriptError::EngineFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is wrong with the script then.
    #[test]
    fn a_script_that_could_not_start_is_not_blamed() {
        let error = explain((ScriptError::TooManyScripts, &CancellationToken::new()));
        assert!(matches!(error, EngineError::Driver(_)));
    }
}
