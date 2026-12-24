use datawicket_core::{
    catalog::ObjectRef,
    operation::{Risk, Trait},
};
use mongodb::bson::{Bson, Document};

use super::{
    Label, Place, is_database_name,
    names::{
        READS_COLLECTION, REPLACES_COLLECTION, RUNS_JAVASCRIPT, WRITES_DOCUMENTS, is_harmless,
    },
    writing_to,
};

/// For a filter that is sent on its own.
pub(crate) fn filter_label(filter: &Document) -> Label {
    // Nothing in a filter can name another collection
    Operators { database: "" }.in_document(filter)
}

/// Whether nothing in it runs JavaScript, writes, or is unknown.
pub(crate) fn only_reads(pipeline: &Document) -> bool {
    filter_label(pipeline).risk == Risk::Read
}

/// Finds every operator at every depth, also where the server would refuse it.
#[derive(Clone, Copy)]
pub(super) struct Operators<'a> {
    /// Where a collection without a database is. Not checked here.
    pub database: &'a str,
}

impl Operators<'_> {
    pub(super) fn in_value(self, value: &Bson) -> Label {
        if let Some(document) = value.as_document() {
            return self.in_document(document);
        }
        let items = value.as_array().into_iter().flatten();
        Label::of_all(items.map(|item| self.in_value(item)))
    }

    pub(super) fn in_document(self, document: &Document) -> Label {
        Label::of_all(
            document
                .iter()
                .map(|(name, value)| self.operator(name, value).and(self.in_value(value))),
        )
    }

    fn operator(self, name: &str, value: &Bson) -> Label {
        match name {
            _ if !name.starts_with('$') => Label::plain(Risk::Read),
            // It drops what the collection holds
            REPLACES_COLLECTION => match self.target(value) {
                Some(target) => writing_to(target).and(Label::high(Trait::NoFilter)),
                None => Label::not_understood(),
            },
            WRITES_DOCUMENTS => {
                let into = value.as_document().and_then(|parts| parts.get("into"));
                self.target(into.unwrap_or(value))
                    .map_or_else(Label::not_understood, writing_to)
            }
            _ if RUNS_JAVASCRIPT.contains(&name) => Label::runs_javascript(),
            _ if READS_COLLECTION.contains(&name) => self.read_from(value),
            _ if is_harmless(name) => Label::plain(Risk::Read),
            _ => Label::not_understood(),
        }
    }

    /// `"orders"` or `{ db: "shop", coll: "orders" }`.
    fn target(self, value: &Bson) -> Option<ObjectRef> {
        if let Some(name) = value.as_str() {
            return Place {
                database: self.database,
                collection: name,
            }
            .object();
        }
        let parts = value.as_document()?;
        let database = match parts.get("db") {
            Some(name) => name.as_str().filter(|name| is_database_name(name))?,
            None => self.database,
        };
        let collection = parts.get("coll")?.as_str()?;
        Place {
            database,
            collection,
        }
        .object()
    }

    /// `$unionWith` can name the collection directly or in `coll`, the others do so in `from`.
    /// Without one they read the documents they are given.
    fn read_from(self, value: &Bson) -> Label {
        let parts = value.as_document();
        let source = match parts {
            Some(parts) if parts.contains_key("from") => parts.get("from"),
            Some(parts) if parts.contains_key("coll") => Some(value),
            Some(_) => return Label::plain(Risk::Read),
            None => Some(value),
        };
        source
            .and_then(|source| self.target(source))
            .map_or_else(Label::not_understood, Label::reading)
    }
}
