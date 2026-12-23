mod contents;
mod facts;
mod label;
mod parse;
mod walk;

use datawicket_core::operation::{Operation, Risk};
use tokio_postgres::Client;

use crate::error::PostgresError;
use contents::{Contents, Execution};
use facts::Facts;
pub(crate) use parse::{Parsed, parse_one, read};

/// Splits a source into statements and reads each one, without asking the server.
/// That blocks, for a good part of a second with the largest source it accepts.
pub(crate) async fn statements(source: String) -> Vec<Parsed> {
    let whole = source.clone();
    let reading = tokio::task::spawn_blocking(move || read(&source));
    // It can only fail by panicking.
    reading.await.unwrap_or_else(|_| {
        vec![Parsed {
            source: whole,
            start: 0,
            contents: Contents::not_understood(),
        }]
    })
}

impl Parsed {
    /// Asks the server what the names in the statement stand for right now. Nothing is kept
    /// for later, because `set search_path` or another session can change the answer.
    pub(crate) async fn label(self, client: &Client) -> Result<Operation, tokio_postgres::Error> {
        let facts = match label::needs_facts(&self.source, &self.contents) {
            true => Some(Facts::look_up(client, &self.contents.names).await?),
            false => None,
        };
        Ok(label::label(&self.source, self.contents, facts.as_ref()))
    }
}

/// Labels a source that holds a single statement.
pub(crate) async fn label_one(sql: &str, client: &Client) -> Result<Operation, PostgresError> {
    let statement = only_one(sql).await?;
    Ok(statement.label(client).await?)
}

/// Labels a query that was put together here. `None` when it does more than read. Being built
/// in and harmless is not enough: a volatile function would give another answer the next time.
pub(crate) async fn label_read(
    sql: &str,
    client: &Client,
) -> Result<Option<Operation>, PostgresError> {
    let Parsed { contents, .. } = only_one(sql).await?;
    let facts = Facts::look_up(client, &contents.names).await?;
    let calls_volatile = contents.execution == Execution::Runs && facts.calls_volatile();
    let operation = label::label(sql, contents, Some(&facts));
    let only_reads = operation.risk == Risk::Read && !calls_volatile;
    Ok(only_reads.then_some(operation))
}

async fn only_one(sql: &str) -> Result<Parsed, PostgresError> {
    match <[_; 1]>::try_from(statements(sql.to_owned()).await) {
        Ok([statement]) => Ok(statement),
        Err(_) => Err(PostgresError::NotRebuilt),
    }
}
