use std::sync::Arc;

use datawicket_core::engine::{EngineError, RunEvent, RunHandle, RunRequest};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    connection::{Connection, Connector},
    outbox::{Channel, FinishedPlace},
    reader::Reader,
    run::Run,
};

/// Owns one server connection, made for the first run. Runs take turns.
pub(crate) struct Tab {
    queue: mpsc::UnboundedSender<Waiting>,
    closed: CancellationToken,
    end: DropGuard,
    task: JoinHandle<()>,
}

struct TabRun {
    request: RunRequest,
    reader: Reader,
    finished: FinishedPlace,
}

/// The place of a run in the queue. The run itself is with [`TabRun::wait`], which can end it
/// before its turn.
struct Waiting {
    call: oneshot::Sender<()>,
    run: oneshot::Receiver<TabRun>,
}

impl Tab {
    pub(crate) fn new(connector: Arc<Connector>) -> Self {
        let (queue, waiting) = mpsc::unbounded_channel();
        let closed = CancellationToken::new();
        let worker = Worker { connector };
        Self {
            queue,
            end: closed.clone().drop_guard(),
            closed,
            task: tokio::spawn(worker.serve(waiting)),
        }
    }

    pub(crate) fn run(
        &self,
        (request, channel): (RunRequest, Channel),
    ) -> Result<RunHandle, EngineError> {
        let run = TabRun {
            reader: Reader {
                outbox: channel.outbox,
                cancel: request.cancel.clone(),
                tab_closed: self.closed.clone(),
            },
            request,
            finished: channel.finished,
        };
        let (call, called) = oneshot::channel();
        let (hand_over, handed_over) = oneshot::channel();
        let waiting = Waiting {
            call,
            run: handed_over,
        };
        self.queue.send(waiting).or(Err(EngineError::Lost))?;
        tokio::spawn(run.wait((called, hand_over)));
        Ok(RunHandle {
            events: channel.events,
        })
    }

    /// Cancels the current run and ends the server connection.
    pub(crate) async fn close(self) {
        drop(self.end);
        drop(self.queue);
        // It can only fail by panicking, which drops the connection too.
        self.task.await.unwrap_or(());
    }
}

impl TabRun {
    async fn wait(self, (called, hand_over): (oneshot::Receiver<()>, oneshot::Sender<Self>)) {
        tokio::select! {
            biased;
            () = self.reader.stopped() => {
                self.finished.send(RunEvent::Finished(Err(EngineError::Cancelled)));
            }
            // Handing over fails only when the worker is gone.
            _ = called => hand_over.send(self).unwrap_or(()),
        }
    }
}

impl Waiting {
    /// `None` when the run has ended already.
    async fn take_turn(self) -> Option<TabRun> {
        self.call.send(()).ok()?;
        self.run.await.ok()
    }
}

struct Worker {
    connector: Arc<Connector>,
}

impl Worker {
    async fn serve(self, mut queue: mpsc::UnboundedReceiver<Waiting>) {
        let mut connection = None;
        while let Some(waiting) = queue.recv().await {
            if let Some(run) = waiting.take_turn().await {
                connection = self.perform(run, connection).await;
            }
        }
        if let Some(connection) = connection {
            connection.close().await;
        }
    }

    /// Gives the connection back if it can be used again.
    async fn perform(&self, run: TabRun, connection: Option<Connection>) -> Option<Connection> {
        let TabRun {
            request,
            reader,
            finished,
        } = run;
        let connected = match connection {
            Some(connection) => Ok(connection),
            None => tokio::select! {
                biased;
                () = reader.stopped() => Err(EngineError::Cancelled),
                opened = self.connector.open() => opened,
            },
        };
        let (connection, outcome) = match connected {
            Ok(mut connection) => {
                let outcome = Run { request, reader }.on(&mut connection).await;
                (Some(connection), outcome)
            }
            Err(error) => (None, Err(error)),
        };
        finished.send(RunEvent::Finished(outcome));
        connection.filter(|connection| !connection.link.is_cut())
    }
}
