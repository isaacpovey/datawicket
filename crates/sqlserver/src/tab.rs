use std::sync::Arc;

use datawicket_core::engine::{EngineError, Prepared, RunEvent, RunRequest};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    connection::{Connection, Connector},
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
    /// It may read a filter in another way than a preview does, which has its own connection.
    pub has_own_settings: bool,
}

struct Turn {
    run: Run,
    purpose: Purpose,
}

pub(crate) enum Purpose {
    Run(FinishedPlace),
    /// Only labels what the run would do.
    Question(oneshot::Sender<Result<Prepared, EngineError>>),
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
            place: Place::Free,
        };
        Self {
            queue,
            end: closed.clone().drop_guard(),
            closed,
            task: tokio::spawn(worker.serve(waiting)),
            has_own_settings: false,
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
    place: Place,
}

enum Place {
    Free,
    Open(Box<Connection>),
    /// Nobody has heard yet that the connection is gone, and with it a transaction. A question
    /// that was dropped leaves this behind, so only this tab has lost anything.
    Lost,
}

impl Worker {
    async fn serve(mut self, mut queue: mpsc::UnboundedReceiver<Waiting>) {
        while let Some(waiting) = queue.recv().await {
            if let Some(turn) = waiting.take_turn().await {
                self.perform(turn).await;
            }
        }
        if let Place::Open(connection) = self.place {
            connection.close().await;
        }
    }

    async fn perform(&mut self, Turn { run, purpose }: Turn) {
        let connected = self.connect_for(&run).await;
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
        let is_lost = match &self.place {
            Place::Free => false,
            Place::Open(connection) => !connection.client.is_usable(),
            Place::Lost => true,
        };
        if is_lost {
            self.place = if was_heard { Place::Free } else { Place::Lost };
        }
    }

    async fn connect_for(&mut self, run: &Run) -> Result<&mut Connection, EngineError> {
        let here = match &self.place {
            Place::Lost => return Err(EngineError::Reconnected),
            Place::Open(connection) => Some(connection.id),
            Place::Free => None,
        };
        if run.request.on.is_some() && run.request.on != here {
            return Err(EngineError::Reconnected);
        }
        if here.is_none() {
            let opened = tokio::select! {
                biased;
                () = run.reader.stopped() => return Err(EngineError::Cancelled),
                opened = self.connector.open() => opened?,
            };
            self.place = Place::Open(Box::new(opened));
        }
        match &mut self.place {
            Place::Open(connection) => Ok(connection),
            Place::Free | Place::Lost => Err(EngineError::Lost),
        }
    }
}
