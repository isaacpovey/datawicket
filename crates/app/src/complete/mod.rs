//! Suggestions while typing. Each language has a folder of its own, and the rest is shared.

mod card;
mod completion;
mod details;
mod keys;
mod matching;
mod names;
pub mod sql;
pub mod typing;
mod view;

use std::ops::Range;

use datawicket_core::catalog::ObjectRef;

#[cfg(test)]
pub use self::names::CatalogChanged;
pub use self::{
    completion::{Completion, OpenTable},
    keys::shortcuts,
    names::{Names, Stale, SuggestedNames, Suggesting},
    view::with_completion,
};

/// One line in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub label: String,
    /// The parts of the label that were typed.
    pub matched: Vec<Range<usize>>,
    /// Such as the type of a column.
    pub detail: String,
    pub inserts: Insertion,
    /// What there is to say about it.
    pub subject: Option<Subject>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insertion {
    /// The part of the text that goes away.
    pub replaces: Range<usize>,
    pub text: String,
    /// Where the cursor goes, from the start of the new text.
    pub cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SuggestionKind {
    /// Such as the condition of a join, or a value that a column can have.
    Answer,
    Column,
    Table,
    Function,
    Keyword,
}

/// A name in the text and what it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub range: Range<usize>,
    pub subject: Subject,
}

/// Something in the database that a name in the text stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Table(ObjectRef),
    Column { table: ObjectRef, name: String },
    Function(String),
}

impl Subject {
    /// The table itself, or the one with the column.
    pub fn table(&self) -> Option<&ObjectRef> {
        match self {
            Self::Table(table) | Self::Column { table, .. } => Some(table),
            Self::Function(_) => None,
        }
    }
}
