//! The parts of an `update` or `delete` command, one for each filter. A method makes one of them,
//! and a `bulkWrite` makes many.

use datawicket_js::HostError;
use mongodb::bson::{Bson, Document, doc};

use super::arguments::{Given, Options};

const OF_UPDATE: [&str; 5] = ["arrayFilters", "collation", "hint", "sort", "upsert"];
const OF_REPLACEMENT: [&str; 4] = ["collation", "hint", "sort", "upsert"];
const OF_DELETE: [&str; 2] = ["collation", "hint"];

/// How many documents a statement may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    One,
    Many,
}

pub(super) struct Update {
    pub filter: Document,
    pub update: Bson,
    pub reach: Reach,
}

pub(super) struct Replacement {
    pub filter: Document,
    pub new: Document,
}

pub(super) struct Delete {
    pub filter: Document,
    pub reach: Reach,
}

impl Update {
    pub(super) fn with(self, options: &mut Options) -> Result<Document, HostError> {
        let update = operators(self.update).ok_or_else(|| {
            options.wrong("needs operators such as $set, or a replaceOne for a whole document")
        })?;
        let mut statement = options.take(&OF_UPDATE);
        let is_multi = self.reach == Reach::Many;
        statement.extend(doc! { "q": self.filter, "u": update, "multi": is_multi });
        Ok(statement)
    }
}

impl Replacement {
    pub(super) fn with(self, options: &mut Options) -> Result<Document, HostError> {
        if !is_replacement(&self.new) {
            return Err(options.wrong(NEEDS_REPLACEMENT));
        }
        let mut statement = options.take(&OF_REPLACEMENT);
        statement.extend(doc! { "q": self.filter, "u": self.new, "multi": false });
        Ok(statement)
    }
}

impl Delete {
    pub(super) fn with(self, options: &mut Options) -> Document {
        let limit = match self.reach {
            Reach::One => 1,
            Reach::Many => 0,
        };
        let mut statement = options.take(&OF_DELETE);
        statement.extend(doc! { "q": self.filter, "limit": limit });
        statement
    }
}

pub(super) const NEEDS_REPLACEMENT: &str = "needs a whole document, without operators such as $set";

/// `None` for a whole document, which would replace the one that is there.
pub(super) fn operators(update: Bson) -> Option<Bson> {
    let is_pipeline = update.as_array().is_some_and(|stages| !stages.is_empty());
    let is_operators = update.as_document().is_some_and(|update| {
        !update.is_empty() && update.keys().all(|name| name.starts_with('$'))
    });
    (is_pipeline || is_operators).then_some(update)
}

pub(super) fn is_replacement(document: &Document) -> bool {
    !document.keys().any(|name| name.starts_with('$'))
}
