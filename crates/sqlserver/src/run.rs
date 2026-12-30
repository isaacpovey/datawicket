use std::{
    pin::pin,
    time::{Duration, Instant},
};

use datawicket_core::{
    engine::{EngineError, Prepared, Refusal, RunEvent, RunRequest, RunSummary, Stop},
    operation::{Operation, Risk},
};
use mssql_tds::{
    connection::tds_client::{ExecuteOptions, ResultSet, StatementResult},
    core::CancelHandle,
    error::Error,
};
use tokio::time::{sleep, timeout};

use crate::{
    connection::{CONNECT_TIMEOUT, Client, Connection, ROLL_BACK},
    decode::column,
    error::{Attempt, SqlServerError},
    label::{Parsed, World, learn},
    reader::Reader,
    rows::{Budget, next_chunk},
    sql::statements,
};

const ROLLED_BACK: &str = "The open transaction was rolled back.";

pub(crate) struct Run {
    pub request: RunRequest,
    pub reader: Reader,
}

impl Run {
    pub(crate) async fn on(
        mut self,
        connection: &mut Connection,
    ) -> Result<RunSummary, EngineError> {
        let started = Instant::now();
        let source = std::mem::take(&mut self.request.source);
        let mut runner = self.runner(connection);
        for (index, statement) in statements(&source).into_iter().enumerate() {
            runner.run((index, Parsed::new(&source, statement))).await?;
        }
        Ok(RunSummary {
            returned: runner.budget.returned,
            truncated: runner.budget.truncated,
            took: started.elapsed(),
        })
    }

    /// Labels what [`Self::on`] would run, and leaves the session as it is.
    pub(crate) async fn foresee(
        mut self,
        connection: &mut Connection,
    ) -> Result<Prepared, EngineError> {
        let source = std::mem::take(&mut self.request.source);
        let mut runner = self.runner(connection);
        let on = Some(runner.connection.id);
        let statements = statements(&source).into_iter();
        let parsed = statements.map(|statement| Parsed::new(&source, statement));
        Ok(Prepared {
            operations: runner.label(&parsed.collect::<Vec<_>>()).await?,
            complete: true,
            on,
        })
    }

    fn runner<'a>(&'a mut self, connection: &'a mut Connection) -> Runner<'a> {
        Runner {
            request: &self.request,
            reader: &mut self.reader,
            connection,
            budget: Budget::new(&self.request.limits),
            time_left: self.request.limits.time,
        }
    }
}

struct Runner<'a> {
    request: &'a RunRequest,
    reader: &'a mut Reader,
    connection: &'a mut Connection,
    budget: Budget,
    /// What is left of the statement's time limit. Only waiting for the server counts, not
    /// waiting for a slow reader.
    time_left: Duration,
}

/// What a statement did, as far as the server has said.
#[derive(Default)]
struct Done {
    affected: u64,
    has_rows: bool,
}

/// Whether to go on with what is left of an answer.
#[derive(PartialEq, Eq)]
enum Rest {
    Wanted,
    /// Nobody will read more rows, and leaving them changes nothing.
    Unwanted,
}

impl Runner<'_> {
    async fn run(&mut self, (index, statement): (usize, Parsed<'_>)) -> Result<(), EngineError> {
        let start = statement.start;
        self.time_left = self.request.limits.time;
        // An earlier statement may have changed what a name stands for.
        let mut labels = self.label(std::slice::from_ref(&statement)).await?;
        let operation = labels.pop().ok_or(EngineError::Lost)?;
        self.admit(&operation).await?;
        let (source, risk) = (operation.source.clone(), operation.risk);
        self.reader
            .send(RunEvent::Started {
                index,
                operation,
                on: Some(self.connection.id),
            })
            .await
            .or(Err(EngineError::Cancelled))?;
        let started = Instant::now();
        self.time_left = self.request.limits.time;
        let outcome = self.execute((&source, risk)).await;
        let done = outcome.map_err(|error| self.explain(&error, (&source, start)))?;
        self.reader
            .report(RunEvent::OperationDone {
                index,
                affected: (!done.has_rows).then_some(done.affected),
                took: started.elapsed(),
                returned: None,
            })
            .await;
        Ok(())
    }

    fn explain(&self, error: &SqlServerError, (source, start): (&str, usize)) -> EngineError {
        error.during(&Attempt {
            source,
            start,
            time_limit: self.request.limits.time,
        })
    }

    async fn label(&mut self, statements: &[Parsed<'_>]) -> Result<Vec<Operation>, EngineError> {
        let world = self.look_up(statements).await;
        let world = world.map_err(|error| self.explain(&error, ("", 0)))?;
        let labels = statements.iter().map(|statement| statement.label(&world));
        Ok(labels.collect())
    }

    /// Not stopped half-way, because that can roll back a transaction of the user's.
    async fn look_up(&mut self, statements: &[Parsed<'_>]) -> Result<World, SqlServerError> {
        let limit = self.time_left.min(CONNECT_TIMEOUT);
        let world = timeout(limit, learn(&mut self.connection.client, statements)).await;
        world.or(Err(SqlServerError::LookUpTooSlow))?
    }

    /// The server has no transactions that only read, so a label has to do.
    async fn admit(&self, operation: &Operation) -> Result<(), EngineError> {
        if self.request.read_only && operation.risk > Risk::Read {
            return Err(Refusal::Denied.into());
        }
        tokio::select! {
            biased;
            () = self.reader.stopped() => Err(EngineError::Cancelled),
            admitted = self.request.gate.admit(operation) => Ok(admitted?),
        }
    }

    async fn execute(&mut self, statement: (&str, Risk)) -> Result<Done, SqlServerError> {
        if !self.request.read_only {
            return self.execute_and_settle(statement).await;
        }
        if self.connection.client.tds.has_active_transaction() {
            return Err(SqlServerError::OpenTransaction);
        }
        self.settle("begin transaction").await?;
        let outcome = self.execute_and_settle(statement).await;
        // What a failed answer leaves behind goes with the connection.
        if self.connection.client.is_usable() {
            self.settle(ROLL_BACK).await?;
        }
        outcome
    }

    /// For statements of ours, which are not stopped half-way.
    async fn settle(&mut self, sql: &str) -> Result<(), SqlServerError> {
        let ended = timeout(CONNECT_TIMEOUT, self.connection.client.run(sql)).await;
        ended.or(Err(SqlServerError::Lost))?
    }

    async fn execute_and_settle(
        &mut self,
        statement: (&str, Risk),
    ) -> Result<Done, SqlServerError> {
        let had_transaction = self.connection.client.tds.has_active_transaction();
        let cancel = CancelHandle::new();
        let mut outcome = self.stream(statement, &cancel).await;
        if self.connection.client.tds.has_open_batch()
            && self.connection.client.is_usable()
            && let Err(error) = self.leave_the_rest().await
        {
            outcome = Err(match outcome {
                Err(SqlServerError::Cancelled) => SqlServerError::StopUnconfirmed(Stop::Cancelled),
                Err(SqlServerError::TimedOut) => {
                    SqlServerError::StopUnconfirmed(Stop::TimedOut(self.request.limits.time))
                }
                Ok(_) | Err(_) => error,
            });
        }
        self.pass_on_messages().await;
        // One that is only there for a read-only run ends with it anyway.
        let had_transaction = had_transaction && !self.request.read_only;
        let is_gone = had_transaction && !self.connection.client.tds.has_active_transaction();
        match outcome {
            Ok(_) if is_gone && statement.1 == Risk::Read => Err(SqlServerError::RolledBack),
            Err(error) if is_gone && self.connection.client.is_usable() => {
                let notice = RunEvent::Notice(ROLLED_BACK.to_owned());
                self.reader.report(notice).await;
                Err(error)
            }
            outcome => outcome,
        }
    }

    async fn leave_the_rest(&mut self) -> Result<(), SqlServerError> {
        let client = &mut self.connection.client;
        client.is_waiting = true;
        let left = timeout(CONNECT_TIMEOUT, client.tds.abandon_query(0)).await;
        left.or(Err(SqlServerError::Lost))??;
        client.is_waiting = false;
        Ok(())
    }

    async fn stream(
        &mut self,
        (source, risk): (&str, Risk),
        cancel: &CancelHandle,
    ) -> Result<Done, SqlServerError> {
        let child = cancel.child_handle();
        let options = ExecuteOptions::new().cancel(&child);
        let source = source.to_owned();
        let mut step = self
            .wait(cancel, async |client| {
                client.tds.execute(source, options).await
            })
            .await?;
        let mut done = Done::default();
        let mut rest = Rest::Wanted;
        loop {
            self.pass_on_messages().await;
            match step {
                StatementResult::End => return Ok(done),
                StatementResult::NoRows { rows_affected } => {
                    done.affected += rows_affected.map_or(0, count);
                }
                StatementResult::Rows => {
                    done.has_rows = true;
                    rest = self.pass_on_rows(cancel).await?;
                }
            }
            if rest == Rest::Unwanted && risk == Risk::Read {
                return Ok(done);
            }
            step = self
                .wait(cancel, async |client| client.tds.advance().await)
                .await?;
        }
    }

    async fn pass_on_rows(&mut self, cancel: &CancelHandle) -> Result<Rest, SqlServerError> {
        let columns = self.connection.client.tds.get_metadata();
        let columns = columns.iter().map(column).collect();
        self.reader.send(RunEvent::Columns(columns)).await?;
        loop {
            let budget = self.budget;
            let chunk = self
                .wait(cancel, async |client| next_chunk(client, budget).await)
                .await?;
            self.budget = chunk.budget;
            if !chunk.rows.is_empty() {
                self.reader.send(RunEvent::Rows(chunk.rows)).await?;
            }
            if chunk.budget.truncated {
                return Ok(Rest::Unwanted);
            }
            if chunk.is_last {
                return Ok(Rest::Wanted);
            }
        }
    }

    async fn pass_on_messages(&mut self) {
        for message in self.connection.client.tds.take_info_messages() {
            self.reader.report(RunEvent::Notice(message.message)).await;
        }
    }

    /// When the reader stops or the time runs out, cancels the statement on the server and waits
    /// for it to end.
    async fn wait<T>(
        &mut self,
        cancel: &CancelHandle,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, Error>,
    ) -> Result<T, SqlServerError> {
        if self.reader.has_stopped() {
            return Err(SqlServerError::Cancelled);
        }
        if self.time_left.is_zero() {
            return Err(SqlServerError::TimedOut);
        }
        let asked = Instant::now();
        let ended = self.wait_for_end(cancel, work).await;
        self.time_left = self.time_left.saturating_sub(asked.elapsed());
        let (outcome, stop) = ended?;
        // The server has answered, so the connection can take the next statement.
        self.connection.client.is_waiting = false;
        match (outcome, stop) {
            (Err(Error::OperationCancelledError(_)), Some(stop)) => {
                Err(SqlServerError::Stopped(stop))
            }
            // With a stop too, when it ended before the cancel arrived.
            (outcome, _) => Ok(outcome?),
        }
    }

    /// The outcome, and why it was cancelled if it was.
    async fn wait_for_end<T>(
        &mut self,
        cancel: &CancelHandle,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, Error>,
    ) -> Result<(Result<T, Error>, Option<Stop>), SqlServerError> {
        let limit = self.request.limits.time;
        let client = &mut self.connection.client;
        client.is_waiting = true;
        let mut work = pin!(work(client));
        let stop = tokio::select! {
            biased;
            () = self.reader.stopped() => Stop::Cancelled,
            outcome = &mut work => return Ok((outcome, None)),
            () = sleep(self.time_left) => Stop::TimedOut(limit),
        };
        cancel.cancel();
        let ended = timeout(CONNECT_TIMEOUT, work).await;
        let outcome = ended.or(Err(SqlServerError::StopUnconfirmed(stop)))?;
        Ok((outcome, Some(stop)))
    }
}

fn count<N: TryInto<u64>>(rows: N) -> u64 {
    rows.try_into().unwrap_or_default()
}
