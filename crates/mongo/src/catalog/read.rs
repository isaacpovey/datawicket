use std::{
    ops::ControlFlow,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use mongodb::{
    Client,
    action::Action,
    bson::{Document, RawDocument, RawDocumentBuf},
};
use tokio::time::{Instant, timeout_at};

use super::error::CatalogError;

/// For one call, which may send several commands.
pub(super) const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Names, validators and pipelines can be as long as whoever made them liked.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// What everything that one call reads has together.
pub(crate) struct Call {
    client: Client,
    deadline: Instant,
    /// How many more bytes of answers it may keep.
    room: AtomicUsize,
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
    pub(crate) fn on(client: Client) -> Self {
        Self {
            client,
            deadline: Instant::now() + TIME_LIMIT,
            room: AtomicUsize::new(MAX_ANSWER_BYTES),
        }
    }

    pub(crate) fn reader(&self) -> Reader<'_> {
        Reader {
            call: self,
            deadline: self.deadline,
        }
    }

    fn has_room_for(&self, bytes: usize) -> bool {
        self.room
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

    pub(super) async fn all(
        self,
        database: &str,
        document: Document,
    ) -> Result<Vec<RawDocumentBuf>, CatalogError> {
        let mut documents = Vec::new();
        let mut has_room = true;
        self.each(Command { database, document }, |document| {
            has_room = self.call.has_room_for(document.as_bytes().len());
            if !has_room {
                return ControlFlow::Break(());
            }
            documents.push(document.to_owned());
            ControlFlow::Continue(())
        })
        .await?;
        has_room
            .then_some(documents)
            .ok_or(CatalogError::AnswerTooLarge)
    }

    /// Holds one batch at a time, which the server keeps to about 16 MB.
    pub(super) async fn each(
        self,
        command: Command<'_>,
        mut visit: impl FnMut(&RawDocument) -> ControlFlow<()>,
    ) -> Result<(), CatalogError> {
        let database = self.call.client.database(command.database);
        let command = self.timed(command.document)?;
        let reading = async {
            let mut cursor = database
                .run_cursor_command(command)
                .optional(
                    self.call.client.selection_criteria().cloned(),
                    |run, servers| run.selection_criteria(servers),
                )
                .await?;
            while cursor.advance().await? && visit(cursor.current()).is_continue() {}
            Ok(())
        };
        timeout_at(self.deadline, reading)
            .await
            .or(Err(CatalogError::TimedOut))?
    }

    /// For commands that answer with a single document.
    pub(super) async fn one(
        self,
        database: &str,
        command: Document,
    ) -> Result<RawDocumentBuf, CatalogError> {
        let command = self.timed(command)?;
        let database = self.call.client.database(database);
        let answer = database
            .run_command(command)
            .optional(
                self.call.client.selection_criteria().cloned(),
                |run, servers| run.selection_criteria(servers),
            )
            .as_raw();
        Ok(timeout_at(self.deadline, answer)
            .await
            .or(Err(CatalogError::TimedOut))??)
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
