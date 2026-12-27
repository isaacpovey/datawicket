use std::{
    ops::ControlFlow,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use mongodb::{
    Client,
    action::Action,
    bson::{Document, RawDocument, RawDocumentBuf},
    options::SelectionCriteria,
};
use tokio::time::{Instant, timeout_at};

use super::error::CatalogError;

/// For one call, which may send several commands.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Names, validators and pipelines can be as long as whoever made them liked.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;
/// What the server lets a document be, with the 16 KiB that it adds for its own use.
const MAX_DOCUMENT_BYTES: usize = (16 * 1024 + 16) * 1024;
/// About what anything kept takes besides its own bytes.
const KEPT_BYTES: usize = 256;

/// What everything that one call reads has together.
pub(crate) struct Call {
    client: Client,
    reads: Option<SelectionCriteria>,
    deadline: Instant,
    bytes_left: AtomicUsize,
}

/// Sends the commands of one call and stops at its limits.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    call: &'a Call,
    deadline: Instant,
}

pub(super) struct Command<'a> {
    pub database: &'a str,
    pub document: Document,
}

impl Call {
    pub(crate) fn on((client, reads): (Client, Option<SelectionCriteria>)) -> Self {
        Self {
            client,
            reads,
            deadline: Instant::now() + TIME_LIMIT,
            bytes_left: AtomicUsize::new(MAX_ANSWER_BYTES),
        }
    }

    pub(crate) fn reader(&self) -> Reader<'_> {
        Reader {
            call: self,
            deadline: self.deadline,
        }
    }

    fn has_room_for(&self, bytes: usize) -> bool {
        self.bytes_left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(bytes)
            })
            .is_ok()
    }
}

impl Reader<'_> {
    pub(super) fn within(self, limit: Duration) -> Self {
        Self {
            deadline: self.deadline.min(Instant::now() + limit),
            ..self
        }
    }

    /// Counts something of this size as part of the answer.
    pub(super) fn keep(self, bytes: usize) -> Result<(), CatalogError> {
        self.call
            .has_room_for(KEPT_BYTES.saturating_add(bytes))
            .then_some(())
            .ok_or(CatalogError::AnswerTooLarge)
    }

    pub(super) async fn all(
        self,
        command: Command<'_>,
    ) -> Result<Vec<RawDocumentBuf>, CatalogError> {
        let mut documents = Vec::new();
        let mut kept = Ok(());
        self.each(command, |document| {
            kept = self.keep(document.as_bytes().len());
            if kept.is_err() {
                return ControlFlow::Break(());
            }
            documents.push(document.to_owned());
            ControlFlow::Continue(())
        })
        .await?;
        kept.map(|()| documents)
    }

    /// Holds one batch at a time. The driver reads a whole one before anything here can refuse
    /// it, and it takes its limit from what the server says about itself. That is 48 MB for a
    /// real server and more for a hostile one.
    pub(super) async fn each(
        self,
        command: Command<'_>,
        mut visit: impl FnMut(&RawDocument) -> ControlFlow<()>,
    ) -> Result<(), CatalogError> {
        let database = self.call.client.database(command.database);
        let command = self.timed(command.document)?;
        let mut goes_on =
            |document: &RawDocument| check_size(document).map(|()| visit(document).is_continue());
        let reading = async {
            let mut cursor = database
                .run_cursor_command(command)
                .optional(self.call.reads.clone(), |run, servers| {
                    run.selection_criteria(servers)
                })
                .await?;
            while cursor.advance().await? && goes_on(cursor.current())? {}
            Ok(())
        };
        timeout_at(self.deadline, reading)
            .await
            .or(Err(CatalogError::TimedOut))?
    }

    /// For commands that answer with a single document.
    pub(super) async fn one(self, command: Command<'_>) -> Result<RawDocumentBuf, CatalogError> {
        let database = self.call.client.database(command.database);
        let command = self.timed(command.document)?;
        let answer = database
            .run_command(command)
            .optional(self.call.reads.clone(), |run, servers| {
                run.selection_criteria(servers)
            })
            .as_raw();
        let answer = timeout_at(self.deadline, answer)
            .await
            .or(Err(CatalogError::TimedOut))??;
        check_size(&answer).map(|()| answer)
    }

    /// The server stops by itself too, in case it does not hear that nobody waits any more.
    fn timed(self, mut command: Document) -> Result<Document, CatalogError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        match i64::try_from(left.as_millis()) {
            Ok(0) | Err(_) => Err(CatalogError::TimedOut),
            Ok(milliseconds) => {
                command.insert("maxTimeMS", milliseconds);
                Ok(command)
            }
        }
    }
}

/// Only a hostile server sends more, and turning that into text would take seconds.
fn check_size(document: &RawDocument) -> Result<(), CatalogError> {
    match document.as_bytes().len() <= MAX_DOCUMENT_BYTES {
        true => Ok(()),
        false => Err(CatalogError::AnswerTooLarge),
    }
}
