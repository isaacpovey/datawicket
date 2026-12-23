use std::sync::Arc;

use datawicket_core::engine::{EngineError, RunEvent, RunRequest};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    classify::Classifier,
    connection::{Connection, Connector},
    reader::Reader,
    run::Run,
};

/// Owns one server connection, made for the first run. Runs take turns.
pub(crate) struct Tab {
    pub runs: mpsc::Sender<TabRun>,
    closed: DropGuard,
    task: JoinHandle<()>,
}

pub(crate) struct TabRun {
    pub request: RunRequest,
    pub events: mpsc::Sender<RunEvent>,
}

impl Tab {
    pub(crate) fn new(connector: Arc<Connector>, classifier: Arc<dyn Classifier>) -> Self {
        let (runs, queue) = mpsc::channel(1);
        let closed = CancellationToken::new();
        let worker = Worker {
            connector,
            classifier,
            closed: closed.clone(),
        };
        Self {
            runs,
            closed: closed.drop_guard(),
            task: tokio::spawn(worker.serve(queue)),
        }
    }

    /// Cancels the current run and ends the server connection.
    pub(crate) async fn close(self) {
        drop(self.closed);
        drop(self.runs);
        // It can only fail by panicking, which drops the connection too.
        self.task.await.unwrap_or(());
    }
}

struct Worker {
    connector: Arc<Connector>,
    classifier: Arc<dyn Classifier>,
    closed: CancellationToken,
}

impl Worker {
    async fn serve(self, mut queue: mpsc::Receiver<TabRun>) {
        let mut connection = None;
        while let Some(TabRun { request, events }) = queue.recv().await {
            let reader = Reader {
                events,
                cancel: request.cancel.clone(),
                tab_closed: self.closed.clone(),
            };
            let run = Run { request, reader };
            connection = self.perform(&run, connection).await;
        }
        if let Some(connection) = connection {
            connection.close().await;
        }
    }

    /// Gives the connection back if it can be used again.
    async fn perform(&self, run: &Run, connection: Option<Connection>) -> Option<Connection> {
        let connected = match connection {
            Some(connection) => Ok(connection),
            None => tokio::select! {
                biased;
                () = run.reader.stopped() => Err(EngineError::Cancelled),
                opened = self.connector.open() => opened,
            },
        };
        let (connection, outcome) = match connected {
            Ok(mut connection) => {
                let outcome = run.on(&mut connection, self.classifier.as_ref()).await;
                (reusable(connection, outcome.as_ref().err()), outcome)
            }
            Err(error) => (None, Err(error)),
        };
        run.reader.report(RunEvent::Finished(outcome)).await;
        connection
    }
}

/// After a failure that did not come from the server, nobody knows what it will answer next.
fn reusable(connection: Connection, error: Option<&EngineError>) -> Option<Connection> {
    match error {
        Some(EngineError::Lost | EngineError::Driver(_)) => {
            connection.link.cut();
            None
        }
        _ => Some(connection),
    }
}
