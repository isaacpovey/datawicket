use std::sync::Arc;

use datawicket_core::{
    connection::TabId,
    engine::{EngineError, RunEvent, Session},
};
use datawicket_runtime::{ConnectionError, ConnectionState, Connections, SessionKey};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{
    access::{Access, Run},
    export::{ExportError, Exports, Target},
    question::dangers,
};
use crate::bridge::Bridge;

/// Updates waiting for the UI thread before the engine has to wait.
const UPDATE_BUFFER: usize = 16;

/// Does everything one tab asks of one connection, one thing after the other.
///
/// Dropping it cancels what runs and ends the tab's server connection.
pub struct Runner {
    /// The user name on the server, once a run has got that far.
    pub user: watch::Receiver<Option<String>>,
    jobs: mpsc::UnboundedSender<Job>,
    alive: CancellationToken,
    _end: DropGuard,
}

pub struct RunnerSetup {
    pub connections: Connections,
    pub exports: Exports,
    pub key: SessionKey,
    pub tab: TabId,
}

#[derive(Debug)]
pub enum Update {
    Event(RunEvent),
    /// The run did not start. The last update.
    Failed(ConnectionError),
}

pub struct Export {
    pub run: Run,
    pub target: Target,
    /// Gets the number of rows written so far.
    pub progress: watch::Sender<u64>,
}

pub struct Prepare {
    pub source: Arc<String>,
    pub cancel: CancellationToken,
}

type Dangers = Option<Vec<String>>;
type Answer<T> = oneshot::Sender<T>;

enum Job {
    Prepare(Prepare, Answer<Result<Dangers, ConnectionError>>),
    Run(Access, Run, mpsc::Sender<Update>),
    Export(Export, Answer<Result<u64, ExportError>>),
}

impl Runner {
    pub fn start(bridge: &Bridge, setup: RunnerSetup) -> Self {
        let (jobs, waiting) = mpsc::unbounded_channel();
        let alive = CancellationToken::new();
        let (user_name, user) = watch::channel(None);
        let worker = Worker {
            setup,
            alive: alive.clone(),
            user: user_name,
        };
        // It outlives the tab for as long as cancelling on the server takes.
        bridge.run(worker.work(waiting)).detach();
        Self {
            user,
            jobs,
            _end: alive.clone().drop_guard(),
            alive,
        }
    }

    /// Cancels one job. Dropping the runner cancels them all.
    pub fn cancellation(&self) -> CancellationToken {
        self.alive.child_token()
    }

    /// What a person should know before this runs. The answer is an error when the worker is gone.
    pub fn dangers(&self, prepare: Prepare) -> oneshot::Receiver<Result<Dangers, ConnectionError>> {
        let (answer, prepared) = oneshot::channel();
        self.queue(Job::Prepare(prepare, answer));
        prepared
    }

    /// Ends after the last update, or early when the worker is gone.
    pub fn run(&self, access: Access, run: Run) -> mpsc::Receiver<Update> {
        let (updates, received) = mpsc::channel(UPDATE_BUFFER);
        self.queue(Job::Run(access, run, updates));
        received
    }

    /// The answer is how many rows were written.
    pub fn export(&self, export: Export) -> oneshot::Receiver<Result<u64, ExportError>> {
        let (answer, written) = oneshot::channel();
        self.queue(Job::Export(export, answer));
        written
    }

    fn queue(&self, job: Job) {
        // Without a worker the job is dropped, which ends whatever waits for its answer.
        self.jobs.send(job).unwrap_or(());
    }
}

struct Worker {
    setup: RunnerSetup,
    alive: CancellationToken,
    user: watch::Sender<Option<String>>,
}

impl Worker {
    async fn work(self, mut jobs: mpsc::UnboundedReceiver<Job>) {
        while let Some(job) = jobs.recv().await {
            match job {
                Job::Prepare(prepare, answer) => {
                    // Nobody waits for the answer once the run was cancelled.
                    answer.send(self.dangers(&prepare).await).unwrap_or(());
                }
                Job::Run(access, run, updates) => {
                    self.run((access, run), updates).await;
                    self.find_user_name();
                }
                Job::Export(export, answer) => {
                    answer.send(self.export(export).await).unwrap_or(());
                }
            }
        }
        self.close_tab().await;
    }

    async fn session(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Arc<dyn Session>, ConnectionError> {
        cancel
            .run_until_cancelled(self.setup.connections.open(self.setup.key))
            .await
            .unwrap_or_else(|| Err(EngineError::Cancelled.into()))
    }

    async fn dangers(&self, prepare: &Prepare) -> Result<Dangers, ConnectionError> {
        let session = self.session(&prepare.cancel).await?;
        let prepared = prepare
            .cancel
            .run_until_cancelled(session.prepare(&prepare.source))
            .await
            .unwrap_or(Err(EngineError::Cancelled))?;
        Ok(dangers(&prepared))
    }

    async fn start(
        &self,
        (access, run): (Access, Run),
    ) -> Result<mpsc::Receiver<RunEvent>, ConnectionError> {
        let session = self.session(&run.cancel).await?;
        Ok(session.run(access.request(run)).await?.events)
    }

    /// Reads every event, also when nobody looks at them any more. The next run in this tab
    /// cannot start before that.
    async fn run(&self, (access, run): (Access, Run), updates: mpsc::Sender<Update>) {
        let cancel = run.cancel.clone();
        let mut events = match self.start((access, run)).await {
            Ok(events) => events,
            Err(error) => {
                // The tab moved on.
                return updates.send(Update::Failed(error)).await.unwrap_or(());
            }
        };
        while let Some(event) = events.recv().await {
            if updates.send(Update::Event(event)).await.is_err() {
                cancel.cancel();
            }
        }
    }

    /// Asks the server, which the next run does not wait for.
    fn find_user_name(&self) {
        if self.user.borrow().is_some() {
            return;
        }
        let (connections, key) = (self.setup.connections.clone(), self.setup.key);
        let (user, alive) = (self.user.clone(), self.alive.clone());
        tokio::spawn(alive.run_until_cancelled_owned(async move {
            // Only shown beside the result, and asked again after the next run.
            if let Ok(session) = connections.open(key).await
                && let Ok(server) = session.server().await
            {
                user.send_replace(server.signed_in_as);
            }
        }));
    }

    /// Runs the statement again without the grid's row limit. Never changes data, so that
    /// exporting what an `insert … returning` returned does not insert it twice.
    async fn export(&self, export: Export) -> Result<u64, ExportError> {
        let cancel = export.run.cancel.clone();
        let mut events = self.start((Access::ReadOnly, export.run)).await?;
        let source = (&mut events, &export.progress);
        let written = self.setup.exports.write(&export.target, source).await;
        if written.is_err() {
            cancel.cancel();
        }
        while events.recv().await.is_some() {}
        written
    }

    async fn close_tab(&self) {
        let RunnerSetup {
            connections,
            key,
            tab,
            ..
        } = &self.setup;
        let is_open = matches!(*connections.state(*key).borrow(), ConnectionState::Open);
        // Without an open session the tab has no server connection left to end.
        if is_open && let Ok(session) = connections.open(*key).await {
            session.close_tab(*tab).await;
        }
    }
}
