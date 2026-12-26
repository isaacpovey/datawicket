use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use datawicket_core::{
    connection::TabId,
    engine::{EngineError, RunEvent, RunRequest, RunSummary, Session, Stop},
};
use datawicket_store::Area;
use tokio::{
    sync::broadcast::Receiver,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{
    Desk,
    covers::{Covers, WhyAsked},
    ending::Subject,
    error::Failure,
    gate::{AgentGate, Objection, Supervised},
    journal::{Closed, Halt, Journal, Sent},
    limits::{DATABASE, MOST_TIME},
    outcome::{Changes, Outcome, StoppedRun},
    question::{AskedOperation, Doubt, Moment, StoredRequest},
    result::Collector,
    standing::access_changed,
};

/// How long a run may take to say how it ended after it was stopped.
const STOPS_WITHIN: Duration = Duration::from_secs(10);

pub(super) struct Job {
    pub request: Arc<StoredRequest>,
    pub operations: Vec<AskedOperation>,
    pub complete: bool,
    pub covers: Covers,
    /// Cancelled when the agent left, unless the person approved this.
    pub gone: CancellationToken,
}

type Finished = Result<RunSummary, EngineError>;

enum Conclusion {
    Over(Outcome),
    /// Nothing was changed, so it can start again once the person allows it.
    NeedsApproval {
        needed: Box<AskedOperation>,
        why: WhyAsked,
    },
}

impl Desk {
    pub(super) async fn run(self: Arc<Self>, job: Job) {
        let Job {
            request,
            operations,
            complete,
            covers,
            gone,
        } = job;
        let run = Arc::new(Supervised {
            desk: Arc::clone(&self),
            request: Arc::clone(&request),
            covers,
            cancel: gone.child_token(),
            journal: Mutex::new(Journal::new(covers)),
        });
        // From before the first look, so that no change goes unnoticed.
        let changes = self.store.changes();
        let session = match run.open().await {
            Ok(session) => session,
            Err(halt) => {
                let subject = Subject::request((request, covers.risk()));
                let outcome = stopped((halt, Changes::default()));
                // Whoever waits for the request hears of a failure.
                self.conclude((subject, outcome)).await.ok();
                return;
            }
        };
        let tab = TabId::generate();
        let (finished, collector) = run.follow_to_its_end((&*session, tab, changes)).await;
        let closed = run.journal().close();
        let reached = closed.reached;
        match conclusion((closed, finished, collector)) {
            Conclusion::Over(outcome) => {
                let subject = Subject::request((request, reached));
                self.conclude((subject, outcome)).await.ok();
                session.close_tab(tab).await;
            }
            Conclusion::NeedsApproval { needed, why } => {
                session.close_tab(tab).await;
                let asked = (operations, *needed);
                self.ask((stuck((request, complete, why), asked), gone))
                    .await;
            }
        }
    }
}

/// The person sees what it turned out to do next to what was expected.
fn stuck(
    (request, complete, why): (Arc<StoredRequest>, bool, WhyAsked),
    (mut operations, needed): (Vec<AskedOperation>, AskedOperation),
) -> Doubt {
    let same =
        |it: &AskedOperation| (&it.operation, it.extent) == (&needed.operation, needed.extent);
    let place = operations.iter().position(same);
    let needed = place.unwrap_or_else(|| {
        operations.push(needed);
        operations.len() - 1
    });
    Doubt {
        request,
        operations,
        complete,
        moment: Moment::WhileItRan { needed },
        why,
    }
}

fn conclusion((closed, finished, collector): (Closed, Finished, Collector)) -> Conclusion {
    let Closed {
        halt,
        changes,
        sent,
        ..
    } = closed;
    let outcome = match (halt, finished) {
        (None, Ok(summary)) => Outcome::Done(Arc::new(collector.into_result((summary, changes)))),
        (None, Err(error)) => Outcome::Failed {
            error: match sent {
                Sent::Nothing => Failure::before_any_statement(error),
                Sent::Something => Failure::Running(error),
            },
            changes,
        },
        (Some(Halt::NeedsApproval { needed, why }), _) if changes.is_empty() => {
            return Conclusion::NeedsApproval { needed, why };
        }
        (Some(halt), Err(EngineError::StopUnconfirmed(_) | EngineError::Lost)) => {
            perhaps_stopped((halt, changes))
        }
        // Also when the engine says that it went well in the end.
        (Some(halt), _) => stopped((halt, changes)),
    };
    Conclusion::Over(outcome)
}

impl Supervised {
    async fn open(&self) -> Result<Arc<dyn Session>, Halt> {
        if let Some(halt) = self.objection_now().await {
            return Err(halt);
        }
        let opening = timeout(MOST_TIME, self.desk.open_same(&self.request));
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Halt::Left),
            opened = opening => opened.unwrap_or(Err(too_late(MOST_TIME))).map_err(Halt::Failed),
        }
    }

    /// A new tab each time, so that no transaction, setting or temporary table is left over from
    /// an earlier request.
    pub(super) async fn follow_to_its_end(
        self: &Arc<Self>,
        (session, tab, changes): (&dyn Session, TabId, Receiver<Area>),
    ) -> (Finished, Collector) {
        let request = RunRequest {
            tab,
            source: self.request.source.clone(),
            database: DATABASE,
            limits: self.request.limits,
            read_only: self.covers.is_read_only(),
            gate: Arc::new(AgentGate(Arc::clone(self))),
            cancel: self.cancel.clone(),
        };
        let mut collector = Collector::default();
        // An engine's own time limit can be for each statement. This one is for all of them.
        let limit = self.request.limits.time;
        let ends_at = Instant::now() + limit;
        let finished = {
            let following = self.follow((session, request), &mut collector);
            tokio::pin!(following);
            tokio::select! {
                biased;
                finished = &mut following => {
                    if Instant::now() >= ends_at {
                        self.halt(Halt::TimedOut(limit));
                    } else if let Some(reason) = self.denial_now().await {
                        self.halt(reason);
                    }
                    finished
                }
                reason = self.until_halted((changes, ends_at)) => {
                    self.halt(reason);
                    let late = Err(EngineError::StopUnconfirmed(Stop::Cancelled));
                    timeout(STOPS_WITHIN, following).await.unwrap_or(late)
                }
            }
        };
        (finished, collector)
    }

    async fn follow(
        &self,
        (session, request): (&dyn Session, RunRequest),
        collector: &mut Collector,
    ) -> Finished {
        let mut events = session.run(request).await?.events;
        while let Some(event) = events.recv().await {
            match event {
                RunEvent::Finished(finished) => return finished,
                RunEvent::Started { index, operation } => {
                    self.journal().started((index, &operation));
                }
                RunEvent::OperationDone {
                    index, affected, ..
                } => self.journal().done((index, affected)),
                // Every change may have run until it is done.
                RunEvent::OperationUndone { .. } => {}
                RunEvent::Columns(columns) => collector.columns(columns),
                RunEvent::Rows(rows) => collector.rows(rows),
                RunEvent::Result { label, value } => collector.value((label, value)),
                // Only comes without a limit on bytes, which every request has.
                RunEvent::MoreItems(_) => collector.cut(),
                RunEvent::Print(line) => collector.print(line),
                RunEvent::Notice(line) => collector.notice(line),
            }
        }
        Err(EngineError::Lost)
    }

    async fn until_halted(&self, (changes, ends_at): (Receiver<Area>, Instant)) -> Halt {
        tokio::select! {
            halt = self.until_objected(changes) => halt,
            () = sleep_until(ends_at) => Halt::TimedOut(self.request.limits.time),
            () = self.cancel.cancelled() => Halt::Left,
        }
    }

    async fn until_objected(&self, mut changes: Receiver<Area>) -> Halt {
        loop {
            access_changed(&mut changes).await;
            if let Some(halt) = self.objection_now().await {
                return halt;
            }
        }
    }

    /// For a run that is over. Asking the person about it would come too late.
    async fn denial_now(&self) -> Option<Halt> {
        match self.objection_now().await? {
            Halt::NeedsApproval { .. } => None,
            halt @ (Halt::Denied(_) | Halt::Failed(_) | Halt::TimedOut(_) | Halt::Left) => {
                Some(halt)
            }
        }
    }

    /// Whether anything it was allowed to do so far would no longer be.
    async fn objection_now(&self) -> Option<Halt> {
        let standing = match self.desk.current(&self.request).await {
            Ok(standing) => standing,
            Err(failure) => return Some(Halt::Failed(failure)),
        };
        if let Err(reason) = standing.agent() {
            return Some(Halt::Denied(reason));
        }
        let admitted = self.journal().admitted();
        let now = self.desk.clock.now();
        admitted.into_iter().find_map(|needed| {
            Some(match self.objection((&standing, &needed.operation, now))? {
                Objection::Deny(reason) => Halt::Denied(reason),
                Objection::Ask(why) => {
                    let needed = Box::new(needed);
                    Halt::NeedsApproval { needed, why }
                }
            })
        })
    }
}

fn stopped((halt, changes): (Halt, Changes)) -> Outcome {
    let error = match halt {
        Halt::Denied(reason) => return Outcome::Denied { reason, changes },
        Halt::NeedsApproval { needed, .. } => {
            return Outcome::StoppedPartWay {
                changes,
                needs: Box::new(needed.operation),
            };
        }
        Halt::Failed(error) => error,
        Halt::TimedOut(limit) => too_late(limit),
        Halt::Left => Failure::Running(EngineError::Cancelled),
    };
    Outcome::Failed { error, changes }
}

/// Nobody said that it ended, so it may still go on.
fn perhaps_stopped((halt, changes): (Halt, Changes)) -> Outcome {
    let stop = match halt {
        Halt::TimedOut(limit) => Stop::TimedOut(limit),
        Halt::Left => Stop::Cancelled,
        Halt::Denied(_) | Halt::NeedsApproval { .. } | Halt::Failed(_) => {
            let run = StoppedRun::MayGoOn;
            return stopped((halt, Changes { run, ..changes }));
        }
    };
    Outcome::Failed {
        error: Failure::Running(EngineError::StopUnconfirmed(stop)),
        changes,
    }
}

fn too_late(limit: Duration) -> Failure {
    Failure::Running(EngineError::TimedOut(limit))
}
