//! Says what a command can do from the command itself, the one that is sent. Whatever is not
//! known here is as risky as it gets.

mod commands;
mod filter;
mod names;
mod operators;

use std::collections::BTreeSet;

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    operation::{Risk, Trait},
};

pub(crate) use commands::label;
pub(crate) use filter::may_match_others;
pub(crate) use names::READS_COLLECTION;
pub use names::known_operators;
pub(crate) use operators::{filter_label, only_reads};

use crate::catalog::JavaScript;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Label {
    pub risk: Risk,
    pub traits: BTreeSet<Trait>,
    /// What the command is about comes first.
    pub objects: Vec<ObjectRef>,
    /// Those among them that may be a view, whose pipeline the server then runs too.
    pub reads: Vec<ObjectRef>,
}

impl Label {
    fn plain(risk: Risk) -> Self {
        Self {
            risk,
            traits: BTreeSet::new(),
            objects: vec![],
            reads: vec![],
        }
    }

    fn high(because: Trait) -> Self {
        Self {
            traits: BTreeSet::from([because]),
            ..Self::plain(Risk::High)
        }
    }

    fn not_understood() -> Self {
        Self::high(Trait::NotUnderstood)
    }

    /// At least a change, because nobody can say what the code does.
    fn runs_javascript() -> Self {
        Self {
            risk: Risk::Change,
            ..Self::high(Trait::HiddenEffects)
        }
    }

    /// For the views that a command reads.
    pub(crate) fn of_reading(views: JavaScript) -> Self {
        match views {
            JavaScript::Possible => Self::runs_javascript(),
            JavaScript::Absent => Self::plain(Risk::Read),
        }
    }

    fn on(object: ObjectRef) -> Self {
        Self {
            objects: vec![object],
            ..Self::plain(Risk::Read)
        }
    }

    fn reading(object: ObjectRef) -> Self {
        Self {
            reads: vec![object.clone()],
            ..Self::on(object)
        }
    }

    pub(crate) fn and(mut self, other: Self) -> Self {
        self.risk = self.risk.max(other.risk);
        self.traits.extend(other.traits);
        let known = self.objects.len();
        let new = other.objects.into_iter();
        let new: Vec<_> = new
            .filter(|object| !self.objects[..known].contains(object))
            .collect();
        self.objects.extend(new);
        self.reads.extend(other.reads);
        self
    }

    /// The strictest of them all.
    pub(crate) fn of_all(labels: impl IntoIterator<Item = Self>) -> Self {
        labels.into_iter().fold(Self::plain(Risk::Read), Self::and)
    }
}

/// Where a command says that a collection is.
#[derive(Clone, Copy)]
struct Place<'a> {
    database: &'a str,
    collection: &'a str,
}

impl Place<'_> {
    /// `None` for a name that a command could take for something else.
    fn object(self) -> Option<ObjectRef> {
        is_collection_name(self.collection).then(|| ObjectRef {
            kind: ObjectKind::Collection,
            path: vec![self.database.to_owned(), self.collection.to_owned()],
        })
    }
}

/// The server refuses other names when it makes a collection. It has some of its own with `$`,
/// and what they do is not written down.
pub(super) fn is_collection_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['$', '\0'])
}

/// The server's own rule, so that no name can point a command somewhere else.
pub(super) fn is_database_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(|character| "/\\. \"$\0".contains(character))
}

fn database(name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Database,
        path: vec![name.to_owned()],
    }
}

/// Writing here can change users, views, sharding or how the server itself works.
fn belongs_to_the_server(object: &ObjectRef) -> bool {
    match object.path.as_slice() {
        [database, ..] if matches!(database.as_str(), "admin" | "config" | "local") => true,
        [_, collection] => collection.starts_with("system."),
        _ => false,
    }
}

/// What it means to write to a collection.
fn writing_to(target: ObjectRef) -> Label {
    Label::plain(Risk::Change).and(affecting(target))
}

/// A collection that is not only read.
fn affecting(target: ObjectRef) -> Label {
    let own = match belongs_to_the_server(&target) {
        true => Label::high(Trait::HiddenEffects),
        false => Label::plain(Risk::Read),
    };
    own.and(Label::on(target))
}
