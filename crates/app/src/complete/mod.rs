//! Suggestions while typing. Each language has a folder of its own, and the rest is shared.

mod card;
mod completion;
mod details;
mod hinting;
mod keys;
mod known;
mod list;
mod matching;
pub mod mongo;
mod names;
mod rank;
mod samples;
pub mod sql;
pub mod typing;
mod view;

use std::ops::Range;

use datawicket_core::catalog::ObjectRef;

pub use self::{
    completion::{Completion, OpenTable},
    hinting::HintsChanged,
    keys::shortcuts,
    mongo::Hint,
    names::{Names, Stale, SuggestedNames, Suggesting},
    view::with_completion,
};
#[cfg(test)]
pub use self::{known::Known, names::CatalogChanged};

/// What fits at one place.
#[derive(Debug, Default)]
pub struct Answer {
    /// Best first.
    pub suggestions: Vec<Suggestion>,
    /// Where they come from, such as `From 1,000 sampled users`.
    pub note: Option<String>,
    /// With a sample of these, there would be more.
    pub unsampled: Vec<ObjectRef>,
}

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

impl Suggestion {
    /// Whether it is this one in another list, where more may be known about it.
    fn is_same(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.label == other.label
            && self.inserts.text == other.inserts.text
    }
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
