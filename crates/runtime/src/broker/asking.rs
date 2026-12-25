//! A question to the person, from when it is put until it is answered or makes no sense any more.

use std::{pin::pin, sync::Arc, time::Duration};

use datawicket_core::{
    connection::ConnectionId,
    engine::{EngineError, Preview, PreviewRequest, Session},
    value::Value,
};
use tokio::{
    sync::broadcast::Receiver,
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

use super::{
    Desk,
    check::cancelled,
    ending::Subject,
    limits::DATABASE,
    outcome::Outcome,
    question::{
        AskedOperation, Counted, Doubt, OperationPreview, PendingApproval, Sample, to_count,
    },
    standing::{Judgement, access_changed, announced},
    until,
};
use crate::connections::ConsoleGate;

/// For all previews of one question together.
const PREVIEWS_WITHIN: Duration = Duration::from_secs(5);
const MOST_SAMPLE_BYTES: usize = 1024 * 1024;

impl Desk {
    /// The person sees the question before anything is counted for it. Otherwise an agent could
    /// learn from how long that takes, and leave before anybody knows.
    pub(super) async fn ask(self: Arc<Self>, (doubt, gone): (Doubt, CancellationToken)) {
        if gone.is_cancelled() {
            return self.finish((doubt.request.id, cancelled()));
        }
        let question = Arc::new(PendingApproval::new((doubt, self.clock.now())));
        // From before anything is counted, so that no change goes unnoticed.
        let changes = self.connections.data_changes();
        self.requests.ask(Arc::clone(&question));
        let mut watching = pin!(self.watch_over(&question));
        let previews = async {
            tokio::join!(
                self.show_previews(&question),
                self.mark_when_out_of_date((&question, changes)),
            )
        };
        tokio::select! {
            () = &mut watching => return,
            _ = previews => {}
        }
        watching.await;
    }

    /// Takes the question back when it is too late, when what it is about has changed, or when the app
    /// quits.
    async fn watch_over(self: &Arc<Self>, question: &PendingApproval) {
        loop {
            let mut changes = self.store.changes();
            if let Err(outcome) = self.still_makes_sense(question).await {
                return self.take_back((question, outcome)).await;
            }
            tokio::select! {
                () = self.requests.answered(question) => return,
                () = self.quit.cancelled() => {
                    return self.take_back((question, cancelled())).await;
                }
                () = until(&*self.clock, question.expires_at) => {
                    let asked = question.moment;
                    return self.take_back((question, Outcome::Expired { asked })).await;
                }
                () = access_changed(&mut changes) => {}
            }
        }
    }

    pub(super) async fn take_back(
        self: &Arc<Self>,
        (question, outcome): (&PendingApproval, Outcome),
    ) {
        if self.requests.take(question).is_some() {
            let subject = Subject::question(question);
            // Whoever waits for the request hears of a failure.
            self.conclude((subject, outcome)).await.ok();
        }
    }

    async fn still_makes_sense(&self, question: &PendingApproval) -> Result<(), Outcome> {
        let standing = self.current(&question.request).await;
        let standing = standing.map_err(Outcome::failed)?;
        let operations = question.operations.iter().map(|asked| &asked.operation);
        match standing.judge_all(&self.rules, (operations, self.clock.now())) {
            Judgement::Allow | Judgement::Ask(_) => Ok(()),
            Judgement::Deny(reason) => Err(Outcome::denied(reason)),
        }
    }

    /// Adds them one by one. Whoever watches over the question finds out why a connection does
    /// not open.
    async fn show_previews(&self, question: &PendingApproval) {
        let deadline = Instant::now() + PREVIEWS_WITHIN;
        let session = timeout_at(deadline, self.open_same(&question.request)).await;
        let mut room = MOST_SAMPLE_BYTES;
        for index in to_count(&question.operations) {
            let asked = &question.operations[index];
            let at = self.clock.now();
            let preview = match &session {
                Ok(Ok(session)) => match preview((&**session, asked, deadline)).await {
                    Ok(preview) => {
                        let (preview, sample) = with_sample_in(&mut room, preview);
                        OperationPreview::Ready(Counted {
                            preview,
                            sample,
                            at,
                        })
                    }
                    Err(error) => OperationPreview::Failed(error),
                },
                Ok(Err(_)) => OperationPreview::NotCounted,
                Err(_) => OperationPreview::Failed(too_late()),
            };
            self.requests.show_preview((question, index, preview));
        }
    }

    /// Once is enough, because nothing is counted again.
    async fn mark_when_out_of_date(
        &self,
        (question, mut changes): (&PendingApproval, Receiver<ConnectionId>),
    ) {
        let connection = question.request.connection.id;
        announced((&mut changes, |changed| changed == connection)).await;
        self.requests.mark_out_of_date(question);
    }
}

async fn preview(
    (session, asked, deadline): (&dyn Session, &AskedOperation, Instant),
) -> Result<Preview, EngineError> {
    let request = PreviewRequest {
        operation: asked.operation.clone(),
        database: DATABASE,
        before: asked.before,
        gate: Arc::new(ConsoleGate::ReadOnly),
    };
    let counted = timeout_at(deadline, session.preview(request)).await;
    counted.unwrap_or(Err(too_late()))
}

fn too_late() -> EngineError {
    EngineError::TimedOut(PREVIEWS_WITHIN)
}

/// Leaves the rows out once there is no room for them.
fn with_sample_in(room: &mut usize, preview: Preview) -> (Preview, Sample) {
    let left = room.checked_sub(sample_size(&preview));
    *room = left.unwrap_or(0);
    match left {
        Some(_) => (preview, Sample::Shown),
        None => (Preview::without_rows(preview.matched), Sample::TooLarge),
    }
}

fn sample_size(preview: &Preview) -> usize {
    let rows = preview.sample.iter();
    let values = rows.flat_map(|row| row.before.iter().chain(row.after.iter().flatten()));
    values.map(Value::size).sum()
}
