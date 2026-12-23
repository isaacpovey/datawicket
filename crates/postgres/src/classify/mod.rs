mod contents;
mod facts;
mod label;
mod parse;
mod walk;

use datawicket_core::operation::Operation;
use tokio_postgres::Client;

use contents::Contents;
use facts::Facts;
pub(crate) use parse::{Parsed, read};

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
