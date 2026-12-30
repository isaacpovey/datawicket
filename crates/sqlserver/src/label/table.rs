//! The labels that the tests expect, with and without a server.

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    operation::{Operation, Risk, Trait},
};

/// `risk traits | objects | source`, as [`LABELS`] has it.
pub(crate) fn as_row((operation, here): (&Operation, &str)) -> String {
    let risk = match operation.risk {
        Risk::Read => "read",
        Risk::Change => "change",
        Risk::High => "high",
    };
    let traits = operation.traits.iter().map(|reason| match reason {
        Trait::ChangesSchema => " changes_schema",
        Trait::DropsDatabase => " drops_database",
        Trait::NoFilter => " no_filter",
        Trait::HiddenEffects => " hidden_effects",
        Trait::NotUnderstood => " not_understood",
    });
    let objects: Vec<_> = operation
        .objects
        .iter()
        .map(|found| object((found, here)))
        .collect();
    let objects = objects.join(" ");
    let space = if objects.is_empty() { "" } else { " " };
    format!("{risk}{} | {objects}{space}|", traits.collect::<String>())
}

fn object((object, here): (&ObjectRef, &str)) -> String {
    let path = match object.path.as_slice() {
        [database, path @ ..] if database == here => path.join("."),
        path => path.join("/"),
    };
    match object.kind {
        ObjectKind::View => format!("view:{path}"),
        ObjectKind::Function => format!("function:{path}"),
        ObjectKind::Table => path,
        ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::MaterializedView
        | ObjectKind::Type
        | ObjectKind::Collection => format!("{:?}:{path}", object.kind),
    }
}

/// Every labelling bug adds a row. `shop` is the database that a statement is for.
pub(crate) const LABELS: &str = include_str!("labels.txt");
