//! What agents call connections and objects, and what they may have meant.

use std::collections::HashSet;

use datawicket_core::{
    catalog::{CatalogObject, ObjectKind, ObjectRef},
    engine::DatabaseChoice,
};

use crate::broker::VisibleConnection;

/// Such as the tables of a very large database. The rest get no suggestion.
const MOST_COMPARED: usize = 10_000;
/// Comparing takes the product of both lengths. No name that somebody types is longer.
const LONGEST_COMPARED: usize = 200;

/// One thing an agent can choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice<T> {
    /// What agents are shown.
    pub label: String,
    /// Works too when nothing else has it.
    pub short: String,
    pub item: T,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotFound {
    Unknown { closest: Option<String> },
    Several(Vec<String>),
}

/// Works out names from what the agent may see and nothing else, so that a hidden connection
/// with the same name does not show.
pub(super) fn connections(visible: Vec<VisibleConnection>) -> Vec<Choice<VisibleConnection>> {
    let names: Vec<_> = visible
        .iter()
        .map(|one| one.connection.name.clone())
        .collect();
    let label = |one: &VisibleConnection| {
        let name = &one.connection.name;
        match names.iter().filter(|other| *other == name).count() {
            1 => name.clone(),
            _ => format!("{}/{name}", one.folders.join("/")),
        }
    };
    let choices = visible.into_iter().map(|one| Choice {
        label: label(&one),
        short: one.connection.name.clone(),
        item: one,
    });
    choices.collect()
}

/// Only what holds rows or documents.
pub(super) fn objects(
    (catalog, databases): (Vec<CatalogObject>, DatabaseChoice),
) -> Vec<Choice<CatalogObject>> {
    let readable = catalog.into_iter().filter(|one| match one.object.kind {
        ObjectKind::Table
        | ObjectKind::View
        | ObjectKind::MaterializedView
        | ObjectKind::Collection => true,
        ObjectKind::Database | ObjectKind::Schema | ObjectKind::Function | ObjectKind::Type => {
            false
        }
    });
    let choices = readable.map(|one| Choice {
        label: object_name((&one.object, databases)),
        short: one.object.path.last().cloned().unwrap_or_default(),
        item: one,
    });
    choices.collect()
}

/// As it is written in a query. The database is left out where a query cannot name one.
pub(super) fn object_name((object, databases): (&ObjectRef, DatabaseChoice)) -> String {
    let from = match databases {
        DatabaseChoice::OnePerConnection => 1,
        DatabaseChoice::OnePerRun { .. } => 0,
    };
    object.path.get(from..).unwrap_or_default().join(".")
}

pub(super) fn find<T: Clone>(
    (choices, wanted): (&[Choice<T>], &str),
) -> Result<Choice<T>, NotFound> {
    let by_label = choices.iter().any(|choice| choice.label == wanted);
    let is_meant = |choice: &&Choice<T>| match by_label {
        true => choice.label == wanted,
        false => choice.short == wanted,
    };
    let meant: Vec<_> = choices.iter().filter(is_meant).collect();
    match *meant {
        [] => Err(NotFound::Unknown {
            closest: closest((labels(choices), wanted)),
        }),
        [only] => Ok(only.clone()),
        [_, _, ..] => {
            let labels = meant.iter().map(|choice| choice.label.clone());
            Err(NotFound::Several(labels.collect()))
        }
    }
}

/// Those whose name is a word of the query.
pub(super) fn named_in<T>((choices, query): (Vec<Choice<T>>, &str)) -> Vec<Choice<T>> {
    let query = query.to_lowercase();
    let words: HashSet<_> = query
        .split(|letter: char| !letter.is_alphanumeric() && letter != '_')
        .collect();
    let mut named = choices;
    named.retain(|choice| words.contains(&*choice.short.to_lowercase()));
    named
}

pub(super) fn labels<T>(choices: &[Choice<T>]) -> impl Iterator<Item = (&str, &str)> {
    choices
        .iter()
        .map(|choice| (choice.label.as_str(), choice.short.as_str()))
}

/// The label of what comes nearest to a name, whether that was written in full or not. `None`
/// when more than a third of it would have to change.
pub(super) fn closest<'a>(
    (choices, wanted): (impl Iterator<Item = (&'a str, &'a str)>, &str),
) -> Option<String> {
    let wanted = wanted.to_lowercase();
    let length = wanted.chars().count();
    if length > LONGEST_COMPARED {
        return None;
    }
    let most = (length / 3).max(1);
    let distance = |name: &str| {
        let name = name.to_lowercase();
        // Every letter more or less is a change of its own.
        let is_near = name.chars().count().abs_diff(length) <= most;
        is_near.then(|| strsim::osa_distance(&name, &wanted))
    };
    let measured = choices.take(MOST_COMPARED).filter_map(|(label, short)| {
        let nearest = [label, short].into_iter().filter_map(distance).min()?;
        (nearest <= most).then_some((nearest, label))
    });
    let (_, label) = measured.min_by_key(|(distance, _)| *distance)?;
    Some(label.to_owned())
}
