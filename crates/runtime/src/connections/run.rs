use std::{pin::pin, sync::Arc};

use datawicket_core::{
    engine::{EngineError, RunEvent, RunRequest, RunSummary, Session},
    operation::Risk,
};
use datawicket_store::{History, HistoryEntry, RunOutcome};
use tokio::{sync::mpsc, time::Instant};

use super::{
    Clock, Owner, SessionKey,
    usage::{TabMark, Usage},
};

#[derive(Clone)]
pub(super) struct RunLog {
    pub history: History,
    pub clock: Arc<dyn Clock>,
}

/// Sends one source to the engine, passes its events on, and writes down how it went.
pub(super) struct Run {
    pub key: SessionKey,
    pub session: Arc<dyn Session>,
    pub usage: Arc<Usage>,
    pub log: RunLog,
}

struct Performed {
    rows: u64,
    outcome: Result<RunSummary, EngineError>,
}

impl Run {
    pub(super) async fn follow(self, request: RunRequest, reader: mpsc::Sender<RunEvent>) {
        let started_at = self.log.clock.now();
        let started = Instant::now();
        let source = request.source.clone();
        let Performed { rows, outcome } = self.until_finished(request, &reader).await;
        let entry = HistoryEntry {
            connection: self.key.connection,
            agent: match self.key.owner {
                Owner::Person => None,
                Owner::Agent(agent) => Some(agent),
            },
            source,
            started_at,
            took: started.elapsed(),
            rows,
            outcome: outcome_of(&outcome),
        };
        // Sending fails only when nobody reads the events any more.
        if self.log.history.record(entry).await.is_err() {
            let warning = "This run could not be saved in the history.".to_owned();
            reader.send(RunEvent::Notice(warning)).await.ok();
        }
        reader.send(RunEvent::Finished(outcome)).await.ok();
    }

    /// When the reader is gone, this cancels the run but still waits to see how it ended.
    async fn until_finished(
        &self,
        request: RunRequest,
        reader: &mpsc::Sender<RunEvent>,
    ) -> Performed {
        let cancel = request.cancel.child_token();
        let request = RunRequest {
            cancel: cancel.clone(),
            ..request
        };
        let mut performing = pin!(self.perform(request, reader));
        tokio::select! {
            biased;
            performed = &mut performing => performed,
            () = reader.closed() => {
                cancel.cancel();
                performing.await
            }
        }
    }

    async fn perform(&self, request: RunRequest, reader: &mpsc::Sender<RunEvent>) -> Performed {
        let using = match self.usage.begin() {
            Ok(using) => using,
            Err(error) => return Performed::not_started(error),
        };
        let relay = Relay {
            reader,
            tab: self.usage.tab(request.tab),
            read_only: request.read_only,
            rows: 0,
        };
        let asked_to_stop = request.cancel.clone();
        let mut performed = match self.session.run(request).await {
            Ok(handle) => relay.pass_on(handle.events).await,
            Err(error) => Performed::not_started(error),
        };
        // Closing a lost session cancels what is left of its runs.
        if self.usage.is_lost()
            && !asked_to_stop.is_cancelled()
            && matches!(performed.outcome, Err(EngineError::Cancelled))
        {
            performed.outcome = Err(EngineError::Lost);
        }
        using.finish(&performed.outcome);
        performed
    }
}

impl Performed {
    fn not_started(error: EngineError) -> Self {
        Self {
            rows: 0,
            outcome: Err(error),
        }
    }
}

struct Relay<'a> {
    reader: &'a mpsc::Sender<RunEvent>,
    tab: Arc<TabMark>,
    read_only: bool,
    rows: u64,
}

impl Relay<'_> {
    async fn pass_on(mut self, mut events: mpsc::Receiver<RunEvent>) -> Performed {
        // An engine that stops without a word may have sent anything.
        let mut outcome = Err(EngineError::Lost);
        while let Some(event) = events.recv().await {
            if let RunEvent::Finished(finished) = event {
                outcome = finished;
                break;
            }
            self.watch(&event);
            // Without a reader the rest is only read to see how the run ends.
            self.reader.send(event).await.ok();
        }
        Performed {
            rows: self.rows,
            outcome,
        }
    }

    fn watch(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Rows(rows) => self.count(rows.len()),
            RunEvent::Documents(documents) => self.count(documents.len()),
            // Everything that can open a transaction has this risk, and so has ending one, so only
            // closing the tab proves that none is open.
            RunEvent::Started { operation, .. }
                if operation.risk == Risk::High && !self.read_only =>
            {
                self.tab.set();
            }
            RunEvent::Started { .. }
            | RunEvent::Columns(_)
            | RunEvent::Print(_)
            | RunEvent::Notice(_)
            | RunEvent::OperationDone { .. }
            | RunEvent::Finished(_) => {}
        }
    }

    fn count(&mut self, rows: usize) {
        self.rows = self
            .rows
            .saturating_add(u64::try_from(rows).unwrap_or(u64::MAX));
    }
}

fn outcome_of(outcome: &Result<RunSummary, EngineError>) -> RunOutcome {
    match outcome {
        Ok(_) => RunOutcome::Succeeded,
        Err(EngineError::Cancelled) => RunOutcome::Cancelled,
        Err(EngineError::Refused(_)) => RunOutcome::Refused,
        Err(
            EngineError::Unreachable { .. }
            | EngineError::SignInRefused
            | EngineError::AwsSessionExpired { .. }
            | EngineError::MissingTool(_)
            | EngineError::Certificate { .. }
            | EngineError::TimedOut(_)
            | EngineError::Query { .. }
            | EngineError::EditConflict
            | EngineError::Unsupported(_)
            | EngineError::Lost
            | EngineError::Driver(_),
        ) => RunOutcome::Failed,
    }
}
