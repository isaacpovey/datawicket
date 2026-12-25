//! What fits at the cursor in a script for MongoDB.
//!
//! The text in front of the cursor is closed so that it can be parsed. From there on, [`reader`]
//! says what an expression stands for, [`role`] what a part of an argument is for, and [`place`]
//! what fits there.

mod catalog;
mod hints;
mod names;
mod nearest;
mod offer;
mod operators;
mod place;
mod reader;
mod role;
mod scan;
mod shape;
mod stages;
#[cfg(test)]
pub mod tests;
mod tree;
mod word;

use std::cell::RefCell;

use datawicket_core::catalog::ObjectRef;

use self::{
    catalog::World,
    offer::{best, quoted},
    reader::Reader,
    shape::Origin,
    tree::Tree,
    word::Word,
};
pub use self::{
    catalog::{Catalog, Samples},
    hints::{Hint, HintRequest, Hints, find_hints},
    shape::Shape,
};
use super::{Answer, rank::Usage};
use crate::console::grouped;

/// More text in front of the cursor than this takes too long to follow.
const FOLLOWED_BYTES: usize = 256 * 1024;

/// Can take a few milliseconds. Never call it on the UI thread.
#[derive(Clone, Copy)]
pub struct CompleteRequest<'a> {
    pub text: &'a str,
    /// In bytes.
    pub cursor: usize,
    pub catalog: &'a Catalog,
    pub samples: &'a Samples,
    /// What `db` means.
    pub database: &'a str,
    pub usage: &'a Usage,
}

pub fn complete(request: CompleteRequest<'_>) -> Answer {
    let CompleteRequest {
        text,
        cursor,
        catalog,
        samples,
        database,
        usage,
    } = request;
    let word = Some(cursor).filter(|cursor| *cursor <= FOLLOWED_BYTES);
    let Some(word) = word.and_then(|cursor| Word::find(text, cursor)) else {
        return Answer::default();
    };
    let repaired = word.repair(text);
    let Some(tree) = Tree::parse(&repaired.text) else {
        return Answer::default();
    };
    let Some(place) = tree.at(&repaired.place) else {
        return Answer::default();
    };
    let world = World {
        catalog,
        samples,
        database,
        unsampled: RefCell::default(),
    };
    let offers = Reader::new(&tree, &world).offers(place, &word);
    Answer {
        note: offers.origin.as_deref().map(note),
        suggestions: best(offers.list, (word, text), usage),
        unsampled: world.unsampled.into_inner().into_iter().collect(),
    }
}

/// What comes before a filter for this collection, to look for what fits in the filter. It is never
/// sent.
pub fn filter_lead(collection: &ObjectRef) -> Option<String> {
    let name = quoted(collection.path.last()?);
    Some(format!("db.getCollection({name}).find("))
}

fn note(origin: &Origin) -> String {
    let documents = grouped(origin.documents);
    format!("From {documents} sampled {}", origin.collection)
}

pub fn count_uses(source: &str, usage: &mut Usage) {
    let names = source.split(|character| !scan::is_name(character));
    names
        .filter(|name| !name.is_empty())
        .for_each(|name| usage.add(name.to_owned()));
}
