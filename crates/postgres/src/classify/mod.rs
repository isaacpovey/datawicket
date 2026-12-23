mod contents;
mod facts;
mod label;
mod parse;
mod walk;

use datawicket_core::operation::{Operation, Risk};
use tokio_postgres::Client;

use contents::{Contents, Execution};
use facts::Facts;
pub(crate) use parse::{Parsed, parse_one, read};

/// Splits a source into statements and reads each one, without asking the server.
/// The parser blocks, and takes seconds for the largest source it accepts.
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

/// Whether a query that was put together here can run without asking anyone. Being built in
/// and harmless is not enough: a volatile function would give another answer the next time.
pub(crate) async fn only_reads(sql: &str, client: &Client) -> Result<bool, tokio_postgres::Error> {
    let statements = statements(sql.to_owned()).await;
    let Ok([statement]) = <[_; 1]>::try_from(statements) else {
        return Ok(false);
    };
    let facts = Facts::look_up(client, &statement.contents.names).await?;
    let calls_volatile = statement.contents.execution == Execution::Runs && facts.calls_volatile();
    let operation = label::label(sql, statement.contents, Some(&facts));
    Ok(operation.risk == Risk::Read && !calls_volatile)
}
