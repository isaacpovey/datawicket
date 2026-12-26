use std::{future::poll_fn, pin::pin, sync::Arc, time::Duration};

use datawicket_core::{
    connection::ConnectionId,
    engine::{EngineError, RunEvent, RunHandle, RunRequest, RunSummary, Session, Stop},
    operation::Risk,
};
use datawicket_store::{History, HistoryEntry, RunOutcome};
use tokio::{
    sync::{broadcast, mpsc},
    time::Instant,
};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

use super::{
    Clock, Owner, SessionKey,
    data_change::DataChange,
    tabs::Tab,
    usage::{InUse, Usage},
};

/// The engine has a buffer of its own. This one only has to exist.
const EVENT_BUFFER: usize = 1;

#[derive(Clone)]
pub(super) struct RunLog {
    pub history: History,
    pub clock: Arc<dyn Clock>,
    /// Quitting waits for this, so a run is only in here until it is written down.
    pub work: TaskTracker,
    pub quit: CancellationToken,
    pub data_changes: broadcast::Sender<ConnectionId>,
}

/// Sends one source to the engine, passes its events on, and writes down how it went.
pub(super) struct Run {
    pub key: SessionKey,
    pub session: Arc<dyn Session>,
    pub default_database: Option<String>,
    pub usage: Arc<Usage>,
    pub log: RunLog,
}

type Outcome = Result<RunSummary, EngineError>;
type Accepted = Result<(InUse, mpsc::Receiver<RunEvent>), EngineError>;

impl Run {
    /// Returns once the engine has the run, so runs in one tab keep their order. Dropping this
    /// before then sends nothing.
    pub(super) async fn start(self, request: RunRequest) -> RunHandle {
        let started = Instant::now();
        let entry = self.new_entry(&request);
        let (reader, events) = mpsc::channel(EVENT_BUFFER);
        let mut relay = Relay {
            reader,
            stop: request.cancel.child_token(),
            cancel: request.cancel.clone(),
            tab: self.usage.tab(request.tab),
            read_only: request.read_only,
            connection: self.key.connection,
            data_changes: self.log.data_changes.clone(),
            change: None,
            rows: 0,
            is_cut_off: false,
            missed: vec![],
        };
        let request = RunRequest {
            cancel: relay.stop.clone(),
            ..request
        };
        let (accepted, unwritten) = self.hand_over_tracked(request).await;
        // A task of its own, because the run has to be written down even if the caller leaves.
        tokio::spawn(async move {
            let outcome = self.follow(&mut relay, accepted).await;
            let entry = HistoryEntry {
                took: started.elapsed(),
                rows: relay.rows,
                outcome: outcome_to_save(&outcome),
                // It is over before anybody hears how it ended.
                may_have_changed: relay.change.take().is_some(),
                ..entry
            };
            let saved = self.log.history.record(entry).await;
            drop(unwritten);
            // Sending fails only when nobody reads the events any more.
            if saved.is_err() {
                let warning = "This run could not be saved in the history.".to_owned();
                relay.reader.send(RunEvent::Notice(warning)).await.ok();
            }
            for started in relay.missed {
                relay.reader.send(started).await.ok();
            }
            relay.reader.send(RunEvent::Finished(outcome)).await.ok();
        });
        RunHandle { events }
    }

    fn new_entry(&self, request: &RunRequest) -> HistoryEntry {
        HistoryEntry {
            connection: self.key.connection,
            agent: match self.key.owner {
                Owner::Person => None,
                Owner::Agent(agent) => Some(agent),
            },
            database: self.default_database.clone().map(|default| {
                let named = request.database.clone();
                named.unwrap_or(default)
            }),
            source: request.source.clone(),
            started_at: self.log.clock.now(),
            took: Duration::ZERO,
            rows: 0,
            outcome: RunOutcome::Lost,
            may_have_changed: false,
        }
    }

    /// Also returns what makes quitting wait until the run is written down. It is held during each
    /// poll but not in between, because the caller may never poll again.
    async fn hand_over_tracked(&self, request: RunRequest) -> (Accepted, TaskTrackerToken) {
        let mut hand_over = pin!(self.hand_over(request));
        poll_fn(|context| {
            let unwritten = self.log.work.token();
            let accepted = hand_over.as_mut().poll(context);
            accepted.map(|accepted| (accepted, unwritten))
        })
        .await
    }

    async fn hand_over(&self, request: RunRequest) -> Accepted {
        let using = self.usage.begin_in(request.tab)?;
        let cancel = request.cancel.clone();
        let accepted = tokio::select! {
            biased;
            // First, because nobody waits for a run that starts after the app began to quit.
            () = self.log.quit.cancelled() => Err(EngineError::Cancelled),
            accepted = self.session.run(request) => accepted,
            () = cancel.cancelled() => Err(EngineError::Cancelled),
        };
        match accepted {
            Ok(handle) => Ok((using, handle.events)),
            Err(error) => {
                using.finish(&Err::<(), _>(error.clone()));
                Err(error)
            }
        }
    }

    async fn follow(&self, relay: &mut Relay, accepted: Accepted) -> Outcome {
        let (using, events) = accepted?;
        let outcome = self.until_finished(relay, events).await;
        // Closing a lost session cancels what is left of its runs.
        let outcome = match outcome {
            Err(EngineError::Cancelled | EngineError::StopUnconfirmed(Stop::Cancelled))
                if self.usage.is_lost() && !relay.cancel.is_cancelled() =>
            {
                Err(EngineError::Lost)
            }
            outcome => outcome,
        };
        using.finish(&outcome);
        outcome
    }

    /// Once nobody wants the rest, this stops the run but still waits to see how it ended.
    async fn until_finished(&self, relay: &mut Relay, events: mpsc::Receiver<RunEvent>) -> Outcome {
        let reader = relay.reader.clone();
        let stop = relay.stop.clone();
        let stop_when_unwanted = async {
            tokio::select! {
                () = reader.closed() => {}
                _ = self.usage.ended() => {}
            }
            stop.cancel();
            std::future::pending().await
        };
        tokio::select! {
            biased;
            outcome = relay.pass_on(events) => outcome,
            // The server may take longer than the app has left.
            () = self.log.quit.cancelled() => Err(EngineError::Lost),
            outcome = stop_when_unwanted => outcome,
        }
    }
}

struct Relay {
    reader: mpsc::Sender<RunEvent>,
    /// What the caller cancels.
    cancel: CancellationToken,
    /// What the engine sees. Also cancelled when nobody wants the rest of the run.
    stop: CancellationToken,
    tab: Tab,
    read_only: bool,
    connection: ConnectionId,
    data_changes: broadcast::Sender<ConnectionId>,
    /// From the first operation on that may change data.
    change: Option<DataChange>,
    rows: u64,
    /// Whether the reader missed events.
    is_cut_off: bool,
    /// What started meanwhile. The reader gets it at the end, to know whether data may have changed.
    missed: Vec<RunEvent>,
}

impl Relay {
    async fn pass_on(&mut self, mut events: mpsc::Receiver<RunEvent>) -> Outcome {
        while let Some(event) = events.recv().await {
            if let RunEvent::Finished(outcome) = event {
                return outcome.map(|summary| RunSummary {
                    truncated: summary.truncated || self.is_cut_off,
                    ..summary
                });
            }
            self.watch(&event);
            let missed = match self.is_cut_off {
                true => Some(event),
                false => self.forward(event).await,
            };
            self.is_cut_off = missed.is_some();
            let started = missed.filter(|event| matches!(event, RunEvent::Started { .. }));
            self.missed.extend(started);
        }
        // An engine that stops without a word may have sent anything.
        Err(EngineError::Lost)
    }

    /// Gives back what the reader did not get. A stopped run does not wait for a reader that is
    /// not reading.
    async fn forward(&self, event: RunEvent) -> Option<RunEvent> {
        let room = tokio::select! {
            biased;
            room = self.reader.reserve() => room.ok(),
            () = self.stop.cancelled() => None,
        };
        let Some(room) = room else {
            return Some(event);
        };
        room.send(event);
        None
    }

    fn watch(&mut self, event: &RunEvent) {
        let rows = u64::try_from(event.rows()).unwrap_or(u64::MAX);
        self.rows = self.rows.saturating_add(rows);
        // Everything that can open a transaction has this risk, and so has ending one, so only
        // closing the tab proves that none is open. A tab without a server connection of its own
        // has none.
        if let RunEvent::Started {
            operation,
            on: Some(_),
            ..
        } = event
            && operation.risk == Risk::High
            && !self.read_only
        {
            self.tab.mark();
        }
        if let RunEvent::Started { operation, .. } = event
            && !operation.is_plain_read()
            && !self.read_only
        {
            let changes = self.data_changes.clone();
            self.change = Some(DataChange::begin((self.connection, changes)));
        }
        if let (RunEvent::OperationDone { .. }, Some(change)) = (event, &self.change) {
            change.announce();
        }
    }
}

fn outcome_to_save(outcome: &Outcome) -> RunOutcome {
    match outcome {
        Ok(_) => RunOutcome::Succeeded,
        Err(EngineError::Cancelled) => RunOutcome::Cancelled,
        Err(EngineError::Refused(_)) => RunOutcome::Refused,
        Err(EngineError::Lost | EngineError::StopUnconfirmed(_)) => RunOutcome::Lost,
        Err(
            EngineError::Unreachable { .. }
            | EngineError::SignInRefused
            | EngineError::AwsSessionExpired { .. }
            | EngineError::MissingTool(_)
            | EngineError::Certificate { .. }
            | EngineError::TimedOut(_)
            | EngineError::Query { .. }
            | EngineError::EditConflict { .. }
            | EngineError::PartlySaved { .. }
            | EngineError::Reconnected
            | EngineError::Unsupported(_)
            | EngineError::Driver(_),
        ) => RunOutcome::Failed,
    }
}
