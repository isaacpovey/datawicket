//! What fits at the cursor in a SQL statement.

mod card;
mod catalog;
mod clause;
mod keywords;
mod named;
mod offer;
mod outputs;
mod place;
mod query;
mod rank;
mod scan;
mod statement;
mod tables;
#[cfg(test)]
pub mod tests;
mod word;

use std::collections::HashMap;

pub use self::{
    card::{TableDetail, card},
    catalog::Catalog,
    named::{NameRequest, named_at},
};
use self::{
    place::Place,
    query::Reader,
    rank::best,
    scan::Kind,
    statement::{Statement, unquoted},
    word::WordAtCursor,
};
use super::Suggestion;

/// Can take a few milliseconds. Never call it on the UI thread.
#[derive(Clone, Copy)]
pub struct CompleteRequest<'a> {
    pub text: &'a str,
    /// In bytes.
    pub cursor: usize,
    pub catalog: &'a Catalog,
    pub usage: &'a Usage,
}

/// How often each name was used on this connection.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    uses: HashMap<String, u32>,
}

impl Usage {
    pub fn add(&mut self, source: &str) {
        for token in scan::Tokens::within(source, 0..source.len()) {
            let text = &source[token.range];
            let name = match token.kind {
                Kind::Word => text.to_ascii_lowercase(),
                Kind::QuotedName => unquoted(text, '"').into_owned(),
                Kind::Text
                | Kind::DollarText { .. }
                | Kind::Number
                | Kind::Comment
                | Kind::Open
                | Kind::Close
                | Kind::Comma
                | Kind::Dot
                | Kind::Semicolon
                | Kind::Operator => continue,
            };
            *self.uses.entry(name).or_default() += 1;
        }
    }

    fn of(&self, name: &str) -> u32 {
        self.uses.get(name).copied().unwrap_or(0)
    }
}

/// Best first.
pub fn complete(request: CompleteRequest<'_>) -> Vec<Suggestion> {
    let CompleteRequest { text, cursor, .. } = request;
    let Some(statement) = Statement::at(text, cursor) else {
        return vec![];
    };
    let Some(word) = WordAtCursor::find(&statement, cursor) else {
        return vec![];
    };
    let reader = Reader {
        statement: &statement,
        catalog: request.catalog,
    };
    let offers = Place::find(&reader, &word).offers();
    let word = word.whole_name(&offers, text);
    best(offers, &word, request.usage)
}
