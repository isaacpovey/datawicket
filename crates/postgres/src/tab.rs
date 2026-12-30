use std::sync::Arc;

use datawicket_core::engine::{EngineError, RoutePlan, RunEvent, RunRequest};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    connection::{Connection, Connector, Link},
    reader::Reader,
    run::Run,
};
use datawicket_core::outbox::{FinishedPlace, Outbox};

/// Owns one server connection, made for the first turn. Runs and questions take turns.
pub(crate) struct Tab {
    queue: mpsc::UnboundedSender<Waiting>,
    closed: CancellationToken,
    end: DropGuard,
    task: JoinHandle<()>,
}

struct Turn {
    run: Run,
    purpose: Purpose,
}

pub(crate) enum Purpose {
    Run(FinishedPlace),
    /// Only labels what the run would do.
    Question(oneshot::Sender<Result<RoutePlan, EngineError>>),
}

/// The place of a turn in the queue. The turn itself is with [`Turn::wait`], which can end it
/// before it comes.
struct Waiting {
    call: oneshot::Sender<()>,
    turn: oneshot::Receiver<Turn>,
}

impl Tab {
    pub(crate) fn new(connector: Arc<Connector>) -> Self {
        let (queue, waiting) = mpsc::unbounded_channel();
        let closed = CancellationToken::new();
        let worker = Worker {
            connector,
            open: None,
        };
        Self {
            queue,
            end: closed.clone().drop_guard(),
            closed,
            task: tokio::spawn(worker.serve(waiting)),
        }
    }

    pub(crate) fn queue(
        &self,
        (request, outbox, purpose): (RunRequest, Outbox, Purpose),
    ) -> Result<(), EngineError> {
        let reader = Reader {
            outbox,
            cancel: request.cancel.clone(),
            tab_closed: self.closed.clone(),
        };
        let turn = Turn {
            run: Run { request, reader },
            purpose,
        };
        let (call, called) = oneshot::channel();
        let (hand_over, handed_over) = oneshot::channel();
        let waiting = Waiting {
            call,
            turn: handed_over,
        };
        self.queue.send(waiting).or(Err(EngineError::Lost))?;
        tokio::spawn(turn.wait((called, hand_over)));
        Ok(())
    }

    /// Cancels the current run and ends the server connection.
    pub(crate) async fn close(self) {
        drop(self.end);
        drop(self.queue);
        // It can only fail by panicking, which drops the connection too.
        self.task.await.unwrap_or(());
    }
}

impl Turn {
    async fn wait(self, (called, hand_over): (oneshot::Receiver<()>, oneshot::Sender<Self>)) {
        tokio::select! {
            biased;
            () = self.run.reader.stopped() => {
                match self.purpose {
                    Purpose::Run(finished) => {
                        finished.send(RunEvent::Finished(Err(EngineError::Cancelled)));
                    }
                    // Whoever asked can be gone.
                    Purpose::Question(answer) => {
                        answer.send(Err(EngineError::Cancelled)).unwrap_or(());
                    }
                }
            }
            // Handing over fails only when the worker is gone.
            _ = called => hand_over.send(self).unwrap_or(()),
        }
    }
}

impl Waiting {
    /// `None` when the turn has ended already.
    async fn take_turn(self) -> Option<Turn> {
        self.call.send(()).ok()?;
        self.turn.await.ok()
    }
}

struct Worker {
    connector: Arc<Connector>,
    open: Option<Open>,
}

/// Stays in the schema that it was opened for.
struct Open {
    connection: Connection,
    schema: Option<String>,
}

impl Worker {
    async fn serve(mut self, mut queue: mpsc::UnboundedReceiver<Waiting>) {
        while let Some(waiting) = queue.recv().await {
            if let Some(turn) = waiting.take_turn().await {
                self.perform(turn).await;
            }
        }
        if let Some(open) = self.open {
            open.connection.close().await;
        }
    }

    async fn perform(&mut self, Turn { mut run, purpose }: Turn) {
        let connected = self.connect_for(&mut run).await;
        let was_heard = match purpose {
            Purpose::Run(finished) => {
                let outcome = match connected {
                    Ok(connection) => run.on(connection).await,
                    Err(error) => Err(error),
                };
                finished.send(RunEvent::Finished(outcome));
                true
            }
            Purpose::Question(answer) => {
                let outcome = match connected {
                    Ok(connection) => run.foresee(connection).await,
                    Err(error) => Err(error),
                };
                answer.send(outcome).is_ok()
            }
        };
        // Otherwise the next turn hears that the connection is gone, and with it a transaction,
        // even if it needs nothing from the server.
        if was_heard {
            self.open.take_if(|open| open.connection.link.is_cut());
        }
    }

    async fn connect_for(&mut self, run: &mut Run) -> Result<&mut Connection, EngineError> {
        let link = self.open.as_ref().map(|open| &open.connection.link);
        if link.is_some_and(Link::is_cut) {
            return Err(EngineError::Lost);
        }
        let schema = run.request.schema.clone();
        let stays =
            |open: &Open| Some(open.connection.link.id) == run.request.on && open.schema == schema;
        if run.request.on.is_some() && !self.open.as_ref().is_some_and(stays) {
            return Err(EngineError::Reconnected);
        }
        if let Some(other) = self.open.as_mut().filter(|open| open.schema != schema) {
            run.may_leave(&mut other.connection).await?;
        }
        let other = self.open.take_if(|open| open.schema != schema);
        let open = match self.open.take() {
            Some(open) => open,
            None => tokio::select! {
                biased;
                () = run.reader.stopped() => return Err(EngineError::Cancelled),
                opened = self.replace((other, schema)) => opened?,
            },
        };
        Ok(&mut self.open.insert(open).connection)
    }

    async fn replace(
        &self,
        (other, schema): (Option<Open>, Option<String>),
    ) -> Result<Open, EngineError> {
        if let Some(other) = other {
            other.connection.close().await;
        }
        let connection = self.connector.open_in(schema.as_deref()).await?;
        Ok(Open { connection, schema })
    }
}
