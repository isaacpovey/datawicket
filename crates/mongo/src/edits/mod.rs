//! Saves what was changed in the grid or the tree. An edit finds its document only while the
//! changed fields still have their old values, so it never overwrites the work of somebody else.

mod statement;
#[cfg(test)]
mod tests;

use std::time::Duration;

use datawicket_core::{
    edit::{PlannedEdit, RowEdit},
    engine::{EditRequest, EngineError},
};
use mongodb::{
    Client, ClientSession,
    action::Action,
    bson::{Document, RawDocumentBuf, doc, serialize_to_bson},
};
use tokio::{
    select,
    time::{Instant, sleep_until},
};

use crate::{
    error::{Failures, malformed_answer},
    script::{Connected, count, is_unanswered, write_error},
};
use statement::Statement;

/// For everything that is saved together.
const TIME_LIMIT: Duration = Duration::from_secs(30);
/// What the server says when another transaction changed the same document.
const WRITE_CONFLICT: &str = "WriteConflict";

pub(crate) fn plan(
    edits: &[RowEdit],
    default_database: &str,
) -> Result<Vec<PlannedEdit>, EngineError> {
    let statements = edits.iter().map(|edit| {
        let source = Statement::of(edit, default_database)?.operation.source;
        Ok(PlannedEdit { source })
    });
    statements.collect()
}

pub(crate) struct Saving {
    pub connected: Connected,
    pub default_database: String,
}

/// The commands of one save, on their way to the server.
struct Sender<'a> {
    client: &'a Client,
    saving: &'a Saving,
    /// `None` on a server without transactions.
    session: Option<ClientSession>,
    deadline: Instant,
    explain: fn(&Failures, &mongodb::error::Error) -> EngineError,
}

impl Saving {
    pub(crate) async fn save(self, request: EditRequest) -> Result<(), EngineError> {
        let edits = request.edits.iter();
        let statements = edits
            .map(|edit| Statement::of(edit, &self.default_database))
            .collect::<Result<Vec<_>, _>>()?;
        let mut sender = Sender {
            client: &self.connected.client,
            saving: &self,
            session: None,
            deadline: Instant::now() + TIME_LIMIT,
            explain: Failures::explain,
        };
        let has_transactions = sender.has_transactions().await?;
        // From here on a command may save something.
        sender.explain = Failures::explain_command;
        if has_transactions {
            return sender.save_together(&request, statements).await;
        }
        sender.save_in_turn(&request, statements).await
    }

    fn explain(&self, error: &mongodb::error::Error) -> EngineError {
        self.connected.failures.explain(error)
    }
}

/// Another transaction may have changed the document of this edit, and not be done yet.
fn conflict_or(error: EngineError, edit: usize) -> EngineError {
    match matches!(&error, EngineError::Query { code: Some(code), .. } if code == WRITE_CONFLICT) {
        true => EngineError::EditConflict { edit },
        false => error,
    }
}

impl Sender<'_> {
    async fn has_transactions(&mut self) -> Result<bool, EngineError> {
        let answer = self.send("admin", doc! { "hello": 1 }).await?;
        let is_router = answer.get_str("msg").is_ok_and(|kind| kind == "isdbgrid");
        Ok(is_router || answer.get_str("setName").is_ok())
    }

    /// Dropping this at any point ends the transaction, and nothing is saved.
    async fn save_together(
        mut self,
        request: &EditRequest,
        statements: Vec<Statement>,
    ) -> Result<(), EngineError> {
        let explain = |error| self.saving.explain(&error);
        let mut session = self.client.start_session().await.map_err(explain)?;
        session.start_transaction().await.map_err(explain)?;
        self.session = Some(session);
        for edit in statements.into_iter().enumerate() {
            request.gate.admit(&edit.1.operation).await?;
            self.save_one(edit).await.map_err(|(_, error)| error)?;
        }
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        self.answer(session.commit_transaction()).await
    }

    /// Stops at the first edit that cannot be saved. The ones before it stay.
    async fn save_in_turn(
        mut self,
        request: &EditRequest,
        statements: Vec<Statement>,
    ) -> Result<(), EngineError> {
        for (saved, statement) in statements.into_iter().enumerate() {
            let outcome = match request.gate.admit(&statement.operation).await {
                Ok(()) => self.save_one((saved, statement)).await,
                Err(refusal) => Err((0, refusal.into())),
            };
            match outcome {
                Ok(()) => {}
                Err((0, error)) if saved == 0 => return Err(error),
                Err((also_saved, error)) => {
                    return Err(EngineError::PartlySaved {
                        saved: saved + also_saved,
                        error: Box::new(error),
                    });
                }
            }
        }
        Ok(())
    }

    /// An error comes with how many documents were changed all the same.
    async fn save_one(
        &mut self,
        (edit, statement): (usize, Statement),
    ) -> Result<(), (usize, EngineError)> {
        let mut command = statement.command;
        if self.session.is_none() {
            command.extend(self.write_concern().map_err(|error| (0, error))?);
        }
        let answer = self.send(&statement.database, command).await;
        let answer = answer.map_err(|error| (0, conflict_or(error, edit)))?;
        let changed = usize::from(count(&answer, "n") > 0);
        match (write_error(&answer), changed) {
            (Some(message), changed) => {
                let error = EngineError::Query {
                    message,
                    code: None,
                    position: None,
                };
                Err((changed, error))
            }
            (None, 0) => Err((0, EngineError::EditConflict { edit })),
            (None, _) => Ok(()),
        }
    }

    /// What the connection asks of every write. In a transaction, the driver adds it to the end.
    fn write_concern(&self) -> Result<Document, EngineError> {
        let concern = self.client.write_concern().map(serialize_to_bson);
        let concern = concern.transpose().or(Err(malformed_answer()))?;
        if concern.as_ref().is_some_and(is_unanswered) {
            let what = "saving on a connection that does not wait for the server (w=0)";
            return Err(EngineError::Unsupported(what.to_owned()));
        }
        Ok(concern
            .map(|concern| doc! { "writeConcern": concern })
            .unwrap_or_default())
    }

    async fn send(
        &mut self,
        database: &str,
        mut command: Document,
    ) -> Result<RawDocumentBuf, EngineError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let left = i64::try_from(left.as_millis()).unwrap_or(i64::MAX).max(1);
        command.insert("maxTimeMS", left);
        let mut session = self.session.take();
        let database = self.client.database(database);
        let answer = database
            .run_command(command)
            .optional(session.as_mut(), |run, session| run.session(session))
            .as_raw();
        let answer = self.answer(answer).await;
        self.session = session;
        answer
    }

    async fn answer<T>(
        &self,
        answer: impl IntoFuture<Output = Result<T, mongodb::error::Error>>,
    ) -> Result<T, EngineError> {
        select! {
            () = self.saving.connected.closed.cancelled() => Err(EngineError::Lost),
            () = sleep_until(self.deadline) => Err(EngineError::TimedOut(TIME_LIMIT)),
            answer = answer.into_future() => {
                answer.map_err(|error| (self.explain)(&self.saving.connected.failures, &error))
            }
        }
    }
}
