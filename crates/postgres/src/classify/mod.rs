mod contents;
mod facts;
mod label;
mod parse;
mod walk;

use datawicket_core::operation::{Operation, Risk};
use pg_query::NodeEnum;
use tokio_postgres::Client;

use crate::{error::PostgresError, table::RowSecurity};
use contents::Contents;
use facts::Facts;
pub(crate) use parse::{Parsed, is_quick_to_scan, parse, parse_one, read};

/// Enough to make the time per statement small, and few enough for one question to be quick.
const LOOKED_UP_TOGETHER: usize = 100;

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

/// Labels the statements of a source in order, as if each ran right now.
pub(crate) async fn label_all(
    statements: Vec<Parsed>,
    client: &Client,
) -> Result<Vec<Operation>, tokio_postgres::Error> {
    let mut operations = Vec::with_capacity(statements.len());
    let mut left = statements.into_iter();
    loop {
        let together: Vec<_> = left.by_ref().take(LOOKED_UP_TOGETHER).collect();
        if together.is_empty() {
            return Ok(operations);
        }
        let names: Vec<_> = together
            .iter()
            .map(|each| each.contents.names.as_slice())
            .collect();
        let facts = Facts::look_up_each(client, &names).await?;
        operations.extend(
            together
                .into_iter()
                .zip(&facts)
                .map(|(each, facts)| label::label(&each.source, each.contents, Some(facts))),
        );
    }
}

/// Labels a source that holds a single statement.
pub(crate) async fn label_one(sql: &str, client: &Client) -> Result<Operation, PostgresError> {
    Ok(only_one(sql).await?.label(client).await?)
}

/// Labels a query that was put together here. `None` when it does more than read, or calls
/// anything volatile: even if that is harmless, it would give another answer the next time.
/// Also says whether anything it reads has row security.
pub(crate) async fn label_read(
    sql: &str,
    client: &Client,
) -> Result<Option<(Operation, RowSecurity)>, PostgresError> {
    let Parsed { contents, .. } = only_one(sql).await?;
    let facts = Facts::look_up(client, &contents.names).await?;
    let row_security = facts.row_security();
    Ok(read_operation((sql, contents), &facts).map(|operation| (operation, row_security)))
}

/// Whether [`label_read`] would give each of these a label. Asks the server once.
pub(crate) async fn only_read(
    queries: &[NodeEnum],
    client: &Client,
) -> Result<Vec<bool>, tokio_postgres::Error> {
    let contents: Vec<_> = queries.iter().map(Contents::of).collect();
    let names: Vec<_> = contents.iter().map(|each| each.names.as_slice()).collect();
    let facts = Facts::look_up_each(client, &names).await?;
    Ok(contents
        .into_iter()
        .zip(&facts)
        .map(|(contents, facts)| read_operation(("", contents), facts).is_some())
        .collect())
}

fn read_operation((sql, contents): (&str, Contents), facts: &Facts) -> Option<Operation> {
    let calls_volatile = facts.may_call_volatile(contents.execution);
    let operation = label::label(sql, contents, Some(facts));
    let only_reads = operation.risk == Risk::Read && !calls_volatile;
    only_reads.then_some(operation)
}

async fn only_one(sql: &str) -> Result<Parsed, PostgresError> {
    match <[_; 1]>::try_from(statements(sql.to_owned()).await) {
        Ok([statement]) => Ok(statement),
        Err(_) => Err(PostgresError::NotRebuilt),
    }
}
