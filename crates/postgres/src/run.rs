use std::{
    pin::{Pin, pin},
    time::{Duration, Instant},
};

use datawicket_core::{
    engine::{Column, EngineError, Prepared, RoutePlan, RunEvent, RunRequest, RunSummary, Stop},
    operation::Operation,
};
use tokio::time::{sleep, timeout};
use tokio_postgres::{
    Client, SimpleQueryMessage, Statement, Transaction, error::SqlState, types::Type,
};
use uuid::Uuid;

use crate::{
    classify::{Parsed, distrust_moved_names, label_all, statements},
    connection::{CONNECT_TIMEOUT, Connection, Link},
    decode::type_name,
    error::{Attempt, PostgresError},
    reader::Reader,
    rows::{Budget, Fetch},
};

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
        let statements = statements(self.request.source.clone()).await;
        let mut runner = self.runner(&mut connection.link);
        for (index, statement) in statements.into_iter().enumerate() {
            runner
                .run(&mut connection.client, (index, statement))
                .await?;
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
    ) -> Result<RoutePlan, EngineError> {
        let statements = statements(self.request.source.clone()).await;
        let mut runner = self.runner(&mut connection.link);
        let foreseen = runner.foresee(&connection.client, statements).await;
        foreseen.map_err(|error| runner.fail(&error, ("", 0)))
    }

    /// Fails when leaving this connection would drop what a transaction has done.
    pub(crate) async fn may_leave(
        &mut self,
        connection: &mut Connection,
    ) -> Result<(), EngineError> {
        let mut runner = self.runner(&mut connection.link);
        let left = runner.may_leave(&connection.client).await;
        left.map_err(|error| runner.fail(&error, ("", 0)))
    }

    fn runner<'a>(&'a mut self, link: &'a mut Link) -> Runner<'a> {
        Runner {
            request: &self.request,
            reader: &mut self.reader,
            link,
            budget: Budget::new(&self.request.limits),
            time_left: self.request.limits.time,
        }
    }
}

#[derive(Clone, Copy)]
enum Notices {
    Forward,
    /// For statements the user did not write.
    Drop,
}

enum Portal {
    HasMore,
    Finished,
}

enum Step<T> {
    Ended(T),
    Notice(String),
    Interrupted(Stop),
}

struct Runner<'a> {
    request: &'a RunRequest,
    reader: &'a mut Reader,
    link: &'a mut Link,
    budget: Budget,
    /// What is left of the statement's time limit. Only waiting for the server counts, which
    /// is why this is not `statement_timeout`: that runs on while a slow reader blocks the server.
    time_left: Duration,
}

impl Runner<'_> {
    async fn run(
        &mut self,
        client: &mut Client,
        (index, statement): (usize, Parsed),
    ) -> Result<(), EngineError> {
        self.time_left = self.request.limits.time;
        let start = statement.start;
        let binds = statement.binds_session();
        let operation = self.label(client, statement).await?;
        self.admit(&operation).await?;
        let source = operation.source.clone();
        self.reader
            .send(RunEvent::Started {
                index,
                operation,
                on: Some(self.link.id),
            })
            .await
            .or(Err(EngineError::Cancelled))?;
        let started = Instant::now();
        self.time_left = self.request.limits.time;
        self.link.session_bound |= binds;
        let outcome = self.execute(client, &source).await;
        let affected = outcome.map_err(|error| self.fail(&error, (&source, start)))?;
        let took = started.elapsed();
        self.reader
            .report(RunEvent::OperationDone {
                index,
                affected,
                took,
                returned: None,
            })
            .await;
        Ok(())
    }

    /// The connection is the one that runs the statement, after the statements before it.
    async fn label(
        &mut self,
        client: &Client,
        statement: Parsed,
    ) -> Result<Operation, EngineError> {
        let start = statement.start;
        self.watch(Notices::Drop, statement.label(client))
            .await
            .map_err(|error| self.fail(&error, ("", start)))
    }

    async fn may_leave(&mut self, client: &Client) -> Result<(), PostgresError> {
        match self.settle(pin!(is_in_transaction(client))).await {
            Ok(false) => Ok(()),
            Ok(true) => Err(PostgresError::OpenTransactionElsewhere),
            Err(PostgresError::Server(error))
                if error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) =>
            {
                Err(PostgresError::OpenTransactionElsewhere)
            }
            Err(error) => Err(error),
        }
    }

    /// Asks the server only when a label needs it, so that a lone `rollback` has one in a failed
    /// transaction. A lookup that is stopped would fail the transaction it is in, so there it
    /// gets a savepoint.
    async fn foresee(
        &mut self,
        client: &Client,
        mut statements: Vec<Parsed>,
    ) -> Result<RoutePlan, PostgresError> {
        let needs_facts = statements.iter().any(Parsed::needs_facts);
        let in_transaction = needs_facts && self.settle(pin!(is_in_transaction(client))).await?;
        distrust_moved_names((&mut statements, in_transaction));
        if !in_transaction {
            let prepared = self.look_ahead(client, statements).await?;
            return Ok(if self.link.session_bound {
                RoutePlan::Pinned(prepared)
            } else {
                RoutePlan::Independent(prepared)
            });
        }
        let start = client.batch_execute("savepoint datawicket_question");
        self.settle(pin!(start)).await?;
        let outcome = self.look_ahead(client, statements).await;
        if self.link.is_cut() {
            return outcome.map(RoutePlan::Pinned);
        }
        let end = "rollback to savepoint datawicket_question;
            release savepoint datawicket_question";
        self.end_with((client.batch_execute(end), outcome))
            .await
            .map(RoutePlan::Pinned)
    }

    async fn look_ahead(
        &mut self,
        client: &Client,
        statements: Vec<Parsed>,
    ) -> Result<Prepared, PostgresError> {
        let labels = label_all(statements, client);
        Ok(Prepared {
            operations: self.watch(Notices::Drop, labels).await?,
            complete: true,
            on: Some(self.link.id),
        })
    }

    fn fail(&mut self, error: &PostgresError, (source, start): (&str, usize)) -> EngineError {
        if !error.leaves_connection_usable() {
            self.link.cut();
        }
        error.during(&Attempt {
            source,
            start,
            time_limit: self.request.limits.time,
        })
    }

    async fn admit(&self, operation: &Operation) -> Result<(), EngineError> {
        tokio::select! {
            biased;
            () = self.reader.stopped() => Err(EngineError::Cancelled),
            admitted = self.request.gate.admit(operation) => Ok(admitted?),
        }
    }

    /// Returns how many rows changed, for a statement that returns none.
    async fn execute(
        &mut self,
        client: &mut Client,
        source: &str,
    ) -> Result<Option<u64>, PostgresError> {
        match self.request.read_only {
            true => self.execute_read_only(client, source).await,
            false => self.execute_writable(client, source).await,
        }
    }

    /// Each statement has its own transaction. In a shared one, a `commit` would
    /// let the statements after it write.
    async fn execute_read_only(
        &mut self,
        client: &mut Client,
        source: &str,
    ) -> Result<Option<u64>, PostgresError> {
        if self.wait(is_in_transaction(client)).await? {
            return Err(PostgresError::OpenTransaction);
        }
        let begin = client.build_transaction().read_only(true).start();
        let transaction = self.wait(begin).await?;
        let outcome = self.execute_in(&transaction, source).await;
        self.roll_back((transaction, outcome)).await
    }

    async fn execute_in(
        &mut self,
        transaction: &Transaction<'_>,
        source: &str,
    ) -> Result<Option<u64>, PostgresError> {
        let statement = self.prepare(transaction.client(), source).await?;
        match statement.columns() {
            [] => self
                .wait(transaction.execute(&statement, &[]))
                .await
                .map(Some),
            _ => self.stream(transaction, &statement).await.map(|()| None),
        }
    }

    /// Without rows to read there is no need for a transaction, and some statements,
    /// such as `vacuum`, refuse to run in one.
    async fn execute_writable(
        &mut self,
        client: &mut Client,
        source: &str,
    ) -> Result<Option<u64>, PostgresError> {
        let statement = self.prepare(client, source).await?;
        if statement.columns().is_empty() {
            return self.wait(client.execute(&statement, &[])).await.map(Some);
        }
        if self.wait(is_in_transaction(client)).await? {
            // The driver only gives portals to its own transaction object. Its `begin` changes
            // nothing in a transaction the user opened, and forgetting it leaves theirs open.
            let transaction = self.watch(Notices::Drop, client.transaction()).await?;
            let outcome = self.stream(&transaction, &statement).await;
            let outcome = match outcome {
                Err(PostgresError::Cancelled | PostgresError::TimedOut) => {
                    let ready = transaction.client().check_connection();
                    self.end_with((ready, outcome)).await
                }
                outcome => outcome,
            };
            std::mem::forget(transaction);
            return outcome.map(|()| None);
        }
        let transaction = self.wait(client.transaction()).await?;
        match self.stream(&transaction, &statement).await {
            Ok(()) => self.wait(transaction.commit()).await.map(|()| None),
            Err(error) => self.roll_back((transaction, Err(error))).await,
        }
    }

    async fn prepare(&mut self, client: &Client, source: &str) -> Result<Statement, PostgresError> {
        let statement = self.wait(client.prepare(source)).await?;
        match statement.params() {
            [] => Ok(statement),
            _ => Err(PostgresError::Parameters),
        }
    }

    async fn stream(
        &mut self,
        transaction: &Transaction<'_>,
        statement: &Statement,
    ) -> Result<(), PostgresError> {
        let client = transaction.client();
        let _open_portal = self.wait(transaction.bind(statement, &[])).await?;
        let portal = self
            .wait(newest_portal(client))
            .await?
            .ok_or(PostgresError::MissingPortal)?;
        self.reader
            .send(RunEvent::Columns(columns(statement)))
            .await?;
        let types: Vec<_> = statement
            .columns()
            .iter()
            .map(|column| column.type_().clone())
            .collect();
        while let Portal::HasMore = self
            .fetch(
                client,
                FetchFrom {
                    portal: &portal,
                    types: &types,
                },
            )
            .await?
        {}
        Ok(())
    }

    /// `fetch` instead of the protocol's own way to read a portal, because the driver
    /// asks for binary there and some types, such as `aclitem`, only have a text form.
    async fn fetch(
        &mut self,
        client: &Client,
        from: FetchFrom<'_>,
    ) -> Result<Portal, PostgresError> {
        let size = self.budget.fetch_size();
        let sql = format!("fetch {size} from {}", from.portal);
        let mut messages = pin!(self.wait(client.simple_query_raw(&sql)).await?);
        loop {
            let mut fetch = Fetch {
                messages: messages.as_mut(),
                types: from.types,
            };
            let chunk = self.wait(fetch.next_chunk(self.budget)).await?;
            self.budget = chunk.budget;
            if !chunk.rows.is_empty() {
                self.reader.send(RunEvent::Rows(chunk.rows)).await?;
            }
            match chunk.fetched {
                Some(count) if count == size && !self.budget.truncated => {
                    return Ok(Portal::HasMore);
                }
                Some(_) => return Ok(Portal::Finished),
                None => {}
            }
        }
    }

    async fn wait<T>(
        &mut self,
        work: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, PostgresError> {
        self.watch(Notices::Forward, work).await
    }

    /// Waits for the server while passing on its notices. When the reader stops or the time
    /// runs out, cancels the statement on the server and waits for it to end.
    async fn watch<T>(
        &mut self,
        notices: Notices,
        work: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, PostgresError> {
        if self.reader.has_stopped() {
            return Err(PostgresError::Cancelled);
        }
        if self.time_left.is_zero() {
            return Err(PostgresError::TimedOut);
        }
        let mut work = pin!(work);
        let outcome = loop {
            let notice = match self.next_step(work.as_mut()).await {
                Step::Ended(outcome) => break outcome,
                Step::Notice(notice) => notice,
                Step::Interrupted(stop) => return self.interrupt(work, stop).await,
            };
            if self.pass_on(notice, notices).await.is_err() {
                return self.interrupt(work, Stop::Cancelled).await;
            }
        };
        while let Ok(notice) = self.link.notices.try_recv() {
            if self.pass_on(notice, notices).await.is_err() {
                break;
            }
        }
        Ok(outcome?)
    }

    async fn next_step<T>(&mut self, work: Pin<&mut impl Future<Output = T>>) -> Step<T> {
        let asked = Instant::now();
        let time_limit = self.request.limits.time;
        let step = tokio::select! {
            biased;
            () = self.reader.stopped() => Step::Interrupted(Stop::Cancelled),
            outcome = work => Step::Ended(outcome),
            () = sleep(self.time_left) => Step::Interrupted(Stop::TimedOut(time_limit)),
            Some(notice) = self.link.notices.recv() => Step::Notice(notice),
        };
        self.time_left = self.time_left.saturating_sub(asked.elapsed());
        step
    }

    async fn pass_on(&mut self, notice: String, notices: Notices) -> Result<(), PostgresError> {
        match notices {
            Notices::Forward => self.reader.send(RunEvent::Notice(notice)).await,
            Notices::Drop => Ok(()),
        }
    }

    async fn interrupt<T>(
        &mut self,
        work: Pin<&mut impl Future<Output = Result<T, tokio_postgres::Error>>>,
        stop: Stop,
    ) -> Result<T, PostgresError> {
        if self.link.cancel_statement().await.is_err() {
            self.link.cut();
            return Err(PostgresError::StopUnconfirmed(stop));
        }
        match self.settle(work).await {
            Err(PostgresError::Server(error))
                if error.code() == Some(&SqlState::QUERY_CANCELED) =>
            {
                Err(PostgresError::Stopped(stop))
            }
            // RDS Proxy ignores the cancel.
            Err(PostgresError::Unresponsive) => Err(PostgresError::StopUnconfirmed(stop)),
            // The statement ended before the cancel arrived.
            outcome => outcome,
        }
    }

    /// Gives the outcome back, unless the rollback fails. There is nothing to roll back on a
    /// connection that was cut.
    async fn roll_back<T>(
        &mut self,
        (transaction, outcome): (Transaction<'_>, Result<T, PostgresError>),
    ) -> Result<T, PostgresError> {
        if self.link.is_cut() {
            return outcome;
        }
        self.end_with((transaction.rollback(), outcome)).await
    }

    /// The server first sends the rest of a batch that was on its way, so an answer to `work`
    /// also says that the statement before it has ended.
    async fn end_with<T>(
        &mut self,
        (work, outcome): (
            impl Future<Output = Result<(), tokio_postgres::Error>>,
            Result<T, PostgresError>,
        ),
    ) -> Result<T, PostgresError> {
        let unconfirmed = |stop| Err(PostgresError::StopUnconfirmed(stop));
        match (self.settle(pin!(work)).await, outcome) {
            (Ok(()), outcome) => outcome,
            (Err(_), Err(stopped @ PostgresError::Stopped(_))) => {
                self.link.cut();
                Err(stopped)
            }
            (Err(PostgresError::Unresponsive), Err(PostgresError::Cancelled)) => {
                unconfirmed(Stop::Cancelled)
            }
            (Err(PostgresError::Unresponsive), Err(PostgresError::TimedOut)) => {
                unconfirmed(Stop::TimedOut(self.request.limits.time))
            }
            (Err(error), _) => Err(error),
        }
    }

    /// Lets work that is already on its way end, whether or not anyone is still reading.
    async fn settle<T>(
        &mut self,
        work: Pin<&mut impl Future<Output = Result<T, tokio_postgres::Error>>>,
    ) -> Result<T, PostgresError> {
        let ended = timeout(CONNECT_TIMEOUT, self.link.discard_notices_during(work)).await;
        match ended {
            Ok(outcome) => Ok(outcome?),
            Err(_) => {
                self.link.cut();
                Err(PostgresError::Unresponsive)
            }
        }
    }
}

struct FetchFrom<'a> {
    portal: &'a str,
    types: &'a [Type],
}

pub(crate) fn columns(statement: &Statement) -> Vec<Column> {
    statement
        .columns()
        .iter()
        .map(|column| Column {
            name: column.name().to_owned(),
            type_name: type_name(column.type_()),
        })
        .collect()
}

/// The protocol reports this, but the driver does not pass it on. A setting made for the
/// current transaction is still there in the next statement only if a transaction is open.
/// The value is new each time, because the user can change the setting too.
async fn is_in_transaction(client: &Client) -> Result<bool, tokio_postgres::Error> {
    let mark = Uuid::now_v7().to_string();
    client
        .batch_execute(&format!(
            "select pg_catalog.set_config('datawicket.transaction', '{mark}', true)"
        ))
        .await?;
    let setting = "select pg_catalog.current_setting('datawicket.transaction', true)";
    Ok(single_text(client, setting).await? == Some(mark))
}

/// The driver keeps the names of its portals to itself.
pub(crate) async fn newest_portal(
    client: &Client,
) -> Result<Option<String>, tokio_postgres::Error> {
    let newest = "select pg_catalog.quote_ident(name) from pg_catalog.pg_cursors \
                  order by creation_time desc limit 1";
    single_text(client, newest).await
}

async fn single_text(client: &Client, sql: &str) -> Result<Option<String>, tokio_postgres::Error> {
    let messages = client.simple_query(sql).await?;
    let row = messages.iter().find_map(|message| {
        let SimpleQueryMessage::Row(row) = message else {
            return None;
        };
        Some(row)
    });
    let text = row.map(|row| row.try_get(0)).transpose()?.flatten();
    Ok(text.map(str::to_owned))
}
