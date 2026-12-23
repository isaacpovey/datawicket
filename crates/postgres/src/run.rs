use std::{
    pin::{Pin, pin},
    time::Instant,
};

use datawicket_core::{
    engine::{Column, EngineError, RunEvent, RunRequest, RunSummary},
    operation::Operation,
};
use tokio::time::timeout;
use tokio_postgres::{
    Client, SimpleQueryMessage, Statement, Transaction, error::SqlState, types::Type,
};

use crate::{
    classify::{Classified, Classifier},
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
        &self,
        connection: &mut Connection,
        classifier: &dyn Classifier,
    ) -> Result<RunSummary, EngineError> {
        let started = Instant::now();
        let statements = classifier.classify(&self.request.source).await?;
        let mut runner = Runner {
            request: &self.request,
            reader: &self.reader,
            link: &mut connection.link,
            budget: Budget::new(&self.request.limits),
        };
        for (index, Classified { operation, start }) in statements.into_iter().enumerate() {
            self.admit(&operation).await?;
            let source = operation.source.clone();
            self.reader
                .send(RunEvent::Started { index, operation })
                .await
                .or(Err(EngineError::Cancelled))?;
            let started = Instant::now();
            let affected = runner
                .execute(&mut connection.client, &source)
                .await
                .map_err(|error| {
                    error.during(&Attempt {
                        source: &source,
                        start,
                        took: started.elapsed(),
                        time_limit: self.request.limits.time,
                    })
                })?;
            let took = started.elapsed();
            self.reader
                .report(RunEvent::OperationDone {
                    index,
                    affected,
                    took,
                })
                .await;
        }
        Ok(RunSummary {
            returned: runner.budget.returned,
            truncated: runner.budget.truncated,
            took: started.elapsed(),
        })
    }

    async fn admit(&self, operation: &Operation) -> Result<(), EngineError> {
        tokio::select! {
            biased;
            () = self.reader.stopped() => Err(EngineError::Cancelled),
            admitted = self.request.gate.admit(operation) => Ok(admitted?),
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

struct Runner<'a> {
    request: &'a RunRequest,
    reader: &'a Reader,
    link: &'a mut Link,
    budget: Budget,
}

impl Runner<'_> {
    /// Returns how many rows changed, for a statement that returns none.
    async fn execute(
        &mut self,
        client: &mut Client,
        source: &str,
    ) -> Result<Option<u64>, PostgresError> {
        self.limit_time(client).await?;
        match self.request.read_only {
            true => self.execute_read_only(client, source).await,
            false => self.execute_writable(client, source).await,
        }
    }

    async fn limit_time(&mut self, client: &Client) -> Result<(), PostgresError> {
        // The server takes a 32-bit number, and 0 would turn the limit off.
        let milliseconds = i32::try_from(self.request.limits.time.as_millis())
            .unwrap_or(i32::MAX)
            .max(1);
        let set = format!("set statement_timeout to {milliseconds}");
        match self.wait(client.batch_execute(&set)).await {
            // After an error in the user's transaction the server only accepts its end,
            // which must still get through.
            Err(PostgresError::Server(error))
                if error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) =>
            {
                Ok(())
            }
            outcome => outcome,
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
        self.settle(pin!(transaction.rollback())).await?;
        outcome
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
            std::mem::forget(transaction);
            return outcome.map(|()| None);
        }
        let transaction = self.wait(client.transaction()).await?;
        match self.stream(&transaction, &statement).await {
            Ok(()) => self.wait(transaction.commit()).await.map(|()| None),
            Err(error) => {
                self.settle(pin!(transaction.rollback())).await?;
                Err(error)
            }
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

    /// Waits for the server while passing on its notices. When the reader stops, cancels
    /// the statement on the server and waits for it to end.
    async fn watch<T>(
        &mut self,
        notices: Notices,
        work: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, PostgresError> {
        if self.reader.has_stopped() {
            return Err(PostgresError::Cancelled);
        }
        let mut work = pin!(work);
        let outcome = loop {
            let notice = tokio::select! {
                biased;
                () = self.reader.stopped() => return self.interrupt(work).await,
                outcome = &mut work => break outcome,
                Some(notice) = self.link.notices.recv() => notice,
            };
            if self.pass_on(notice, notices).await.is_err() {
                return self.interrupt(work).await;
            }
        };
        while let Ok(notice) = self.link.notices.try_recv() {
            if self.pass_on(notice, notices).await.is_err() {
                break;
            }
        }
        Ok(outcome?)
    }

    async fn pass_on(&self, notice: String, notices: Notices) -> Result<(), PostgresError> {
        match notices {
            Notices::Forward => self.reader.send(RunEvent::Notice(notice)).await,
            Notices::Drop => Ok(()),
        }
    }

    async fn interrupt<T>(
        &mut self,
        work: Pin<&mut impl Future<Output = Result<T, tokio_postgres::Error>>>,
    ) -> Result<T, PostgresError> {
        if let Err(error) = self.link.cancel_statement().await {
            self.link.cut();
            return Err(error);
        }
        match self.settle(work).await {
            Err(PostgresError::Server(error))
                if error.code() == Some(&SqlState::QUERY_CANCELED) =>
            {
                Err(PostgresError::Cancelled)
            }
            // The statement ended before the cancel arrived.
            outcome => outcome,
        }
    }

    /// Lets work that is already on its way end, whether or not anyone is still reading.
    async fn settle<T>(
        &mut self,
        mut work: Pin<&mut impl Future<Output = Result<T, tokio_postgres::Error>>>,
    ) -> Result<T, PostgresError> {
        let ended = timeout(CONNECT_TIMEOUT, async {
            loop {
                tokio::select! {
                    outcome = &mut work => break outcome,
                    Some(_) = self.link.notices.recv() => {}
                }
            }
        })
        .await;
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

fn columns(statement: &Statement) -> Vec<Column> {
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
async fn is_in_transaction(client: &Client) -> Result<bool, tokio_postgres::Error> {
    client
        .batch_execute("select pg_catalog.set_config('datawicket.transaction', 'open', true)")
        .await?;
    let setting = "select pg_catalog.current_setting('datawicket.transaction', true)";
    Ok(single_text(client, setting).await?.as_deref() == Some("open"))
}

/// The driver keeps the names of its portals to itself.
async fn newest_portal(client: &Client) -> Result<Option<String>, tokio_postgres::Error> {
    let newest = "select pg_catalog.quote_ident(name) from pg_catalog.pg_cursors \
                  order by creation_time desc limit 1";
    single_text(client, newest).await
}

async fn single_text(client: &Client, sql: &str) -> Result<Option<String>, tokio_postgres::Error> {
    let messages = client.simple_query(sql).await?;
    Ok(messages.iter().find_map(|message| {
        let SimpleQueryMessage::Row(row) = message else {
            return None;
        };
        row.get(0).map(str::to_owned)
    }))
}
