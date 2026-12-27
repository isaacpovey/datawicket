use std::sync::{Arc, Weak};

use datawicket_core::{
    connection::{Connection, ServerConnectionId, TabId},
    engine::{EngineError, Place, PrepareRequest, RunEvent, Session},
};
use datawicket_runtime::{ConnectionError, Connections, Owner, SessionKey};
use datawicket_store::Connections as ConnectionStore;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{
    access::{Access, Run, Write, Writes, is_same_place},
    export::{ExportError, Target},
    question::{Dangers, dangers},
    run_error::RunError,
};
use crate::{read_route::ReadRoute, services::Services};

/// Updates waiting for the UI thread before the engine has to wait.
const UPDATE_BUFFER: usize = 16;

/// Does everything one tab asks of one connection, one thing after the other.
///
/// Dropping it cancels what runs and ends the tab's server connection.
pub struct Runner {
    /// The user name on the server, once a run has got that far.
    pub user: watch::Receiver<Option<String>>,
    pub tab: TabId,
    pub reads: ReadRoute,
    jobs: mpsc::UnboundedSender<(ReadRoute, Job)>,
    alive: CancellationToken,
    _end: DropGuard,
}

#[derive(Debug)]
pub enum Update {
    Event(RunEvent),
    /// The run did not start. The last update.
    Failed(RunError),
    /// The last update of a run that could write, for whoever reads how it ended.
    Ended(Write),
}

pub struct Export {
    pub run: Run,
    pub target: Target,
    /// Gets the number of rows written so far.
    pub progress: watch::Sender<u64>,
}

pub struct Prepare {
    pub source: Arc<String>,
    pub schema: Option<String>,
    pub cancel: CancellationToken,
}

pub struct Prepared {
    /// `None` when nothing needs asking.
    pub dangers: Option<Dangers>,
    /// Where the run has to be, or the answer is about something else.
    pub on: Option<ServerConnectionId>,
}

type Answer<T> = oneshot::Sender<T>;

enum Job {
    Prepare(Prepare, Answer<Result<Prepared, RunError>>),
    Run(Access, Run, mpsc::Sender<Update>),
    Export(Export, Answer<Result<u64, ExportError>>),
}

impl Runner {
    /// Every runner has a server connection of its own, so that one that is still stopping does
    /// not close the next one's.
    pub fn start(services: &Services, connection: Connection, writes: Writes) -> Self {
        let (jobs, waiting) = mpsc::unbounded_channel();
        let alive = services.workers.cancellation();
        let (user_name, user) = watch::channel(None);
        let tab = TabId::generate();
        let worker = Worker {
            connections: services.connections.clone(),
            saved: services.saved.store.clone(),
            connection,
            tab,
            session: None,
            reads: ReadRoute::Automatic,
            writes,
            alive: alive.clone(),
            user: user_name,
        };
        services
            .workers
            .start(&services.bridge, worker.work(waiting));
        Self {
            user,
            tab,
            reads: ReadRoute::Automatic,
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
    pub fn prepare(&self, prepare: Prepare) -> oneshot::Receiver<Result<Prepared, RunError>> {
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
        self.jobs.send((self.reads, job)).unwrap_or(());
    }
}

pub fn session_key(connection: &Connection) -> SessionKey {
    SessionKey {
        connection: connection.id,
        owner: Owner::Person,
    }
}

struct Worker {
    connections: Connections,
    saved: ConnectionStore,
    /// What the person saw when they chose what to run.
    connection: Connection,
    tab: TabId,
    /// The one that was used last.
    session: Option<Weak<dyn Session>>,
    reads: ReadRoute,
    writes: Writes,
    alive: CancellationToken,
    user: watch::Sender<Option<String>>,
}

impl Worker {
    async fn work(mut self, mut jobs: mpsc::UnboundedReceiver<(ReadRoute, Job)>) {
        let alive = self.alive.clone();
        while let Some(Some((reads, job))) = alive.run_until_cancelled(jobs.recv()).await {
            self.reads = reads;
            match job {
                Job::Prepare(prepare, answer) => {
                    // Nobody waits for the answer once the run was cancelled.
                    answer.send(self.prepare(&prepare).await).unwrap_or(());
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
        if let Some(session) = self.open_session() {
            session.close_tab(self.tab).await;
        }
    }

    fn open_session(&self) -> Option<Arc<dyn Session>> {
        self.session.as_ref()?.upgrade()
    }

    async fn session(&mut self, cancel: &CancellationToken) -> Result<Arc<dyn Session>, RunError> {
        let session = cancel
            .run_until_cancelled(self.open())
            .await
            .unwrap_or_else(|| Err(EngineError::Cancelled.into()))?;
        self.session = Some(Arc::downgrade(&session));
        Ok(session)
    }

    /// `Connections` follows changed settings to wherever they lead, but what was allowed in the
    /// tab does not.
    async fn open(&self) -> Result<Arc<dyn Session>, RunError> {
        let key = session_key(&self.connection);
        let session = self.reads.open(&self.connections, key).await?;
        let saved = self.saved.load(key.connection).await;
        // After opening, so that no change can come in between.
        if is_same_place(&self.connection, &saved.map_err(ConnectionError::from)?) {
            Ok(session)
        } else {
            Err(RunError::ConnectionChanged)
        }
    }

    async fn prepare(&mut self, prepare: &Prepare) -> Result<Prepared, RunError> {
        let session = self.session(&prepare.cancel).await?;
        let request = PrepareRequest {
            source: &prepare.source,
            place: Some(Place {
                tab: self.tab,
                schema: prepare.schema.as_deref(),
            }),
        };
        let prepared = prepare
            .cancel
            .run_until_cancelled(session.prepare(request))
            .await
            .unwrap_or(Err(EngineError::Cancelled))?;
        Ok(Prepared {
            dangers: dangers(&prepared),
            on: prepared.on,
        })
    }

    async fn start(
        &mut self,
        (access, run): (Access, Run),
    ) -> Result<(Option<Write>, mpsc::Receiver<RunEvent>), RunError> {
        let session = self.session(&run.cancel).await?;
        // Counted before the engine looks at `cancel`. Whoever cancels and then finds nothing
        // counted knows that nothing will be sent.
        let write = (access == Access::Writable).then(|| self.writes.start());
        match session.run(access.request(self.tab, run)).await {
            Ok(started) => Ok((write, started.events)),
            Err(error) => {
                if let Some(write) = write {
                    write.settle();
                }
                Err(error.into())
            }
        }
    }

    /// Reads every event, also when nobody looks at them any more. The next run in this tab
    /// cannot start before that.
    async fn run(&mut self, (access, run): (Access, Run), updates: mpsc::Sender<Update>) {
        let cancel = run.cancel.clone();
        let (write, mut events) = match self.start((access, run)).await {
            Ok(started) => started,
            Err(error) => {
                // The tab moved on.
                return updates.send(Update::Failed(error)).await.unwrap_or(());
            }
        };
        while let Some(event) = events.recv().await {
            let sent = updates.send(Update::Event(event));
            // Nobody reads the updates while the app quits.
            if !matches!(self.alive.run_until_cancelled(sent).await, Some(Ok(()))) {
                cancel.cancel();
            }
        }
        if let Some(write) = write {
            let sent = updates.send(Update::Ended(write));
            drop(self.alive.run_until_cancelled(sent).await);
        }
    }

    /// Asks the server, which the next run does not wait for.
    fn find_user_name(&self) {
        if self.user.borrow().is_some() {
            return;
        }
        let Some(session) = self.open_session() else {
            return;
        };
        let (user, alive) = (self.user.clone(), self.alive.clone());
        tokio::spawn(alive.run_until_cancelled_owned(async move {
            // Only shown beside the result, and asked again after the next run.
            if let Ok(server) = session.server().await {
                user.send_replace(server.signed_in_as);
            }
        }));
    }

    /// Runs the statement again without the grid's row limit. Never changes data, so that
    /// exporting what an `insert … returning` returned does not insert it twice.
    async fn export(&mut self, export: Export) -> Result<u64, ExportError> {
        // Cancelling the person's own would make a failure look like their Cancel.
        let cancel = export.run.cancel.child_token();
        let run = Run {
            cancel: cancel.clone(),
            ..export.run
        };
        let (_, mut events) = self.start((Access::ReadOnly, run)).await?;
        let source = (&mut events, &export.progress);
        let written = export.target.write(source, &cancel).await;
        if written.is_err() {
            cancel.cancel();
        }
        while events.recv().await.is_some() {}
        written
    }
}
