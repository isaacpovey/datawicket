use datawicket_core::catalog::{Enforces, Field, Index, ObjectDetail, ObjectRef, Scans};
use gpui::SharedString;
use time::{Date, OffsetDateTime};

use super::words::line;
use crate::console::{short_count, size};

/// A declared column, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub name: SharedString,
    pub key: Option<Key>,
    pub type_name: SharedString,
    pub nullable: &'static str,
    pub default: SharedString,
    /// What somebody wrote about it, or the labels of an enum.
    pub note: Option<SharedString>,
    /// The table it links to.
    pub points_to: Option<ObjectRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Primary,
    Foreign,
}

/// An index, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexFacts {
    pub name: SharedString,
    pub definition: SharedString,
    pub size: Option<SharedString>,
    pub use_count: Option<UseCount>,
}

/// How often queries read an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UseCount {
    Times(SharedString),
    /// It only takes up space, as far as anybody can tell. With the day that counting began.
    Never(Option<Date>),
}

pub fn columns(detail: &ObjectDetail) -> Vec<Column> {
    detail
        .fields
        .iter()
        .map(|field| column(field, detail))
        .collect()
}

fn column(field: &Field, detail: &ObjectDetail) -> Column {
    let name = field.path.join(".");
    let relation = detail
        .relations
        .iter()
        .find(|it| it.from == detail.object && it.from_fields.contains(&name));
    let type_name = field.types.first().map(|it| line(&it.name));
    Column {
        name: line(&name),
        key: match (field.in_primary_key, relation) {
            (true, _) => Some(Key::Primary),
            (false, Some(_)) => Some(Key::Foreign),
            (false, None) => None,
        },
        type_name: type_name.unwrap_or_default(),
        nullable: match field.nullable {
            true => "yes",
            false => "no",
        },
        default: field.default.as_ref().map(line).unwrap_or_default(),
        note: match (&field.comment, field.allowed_values.as_slice()) {
            (Some(comment), _) => Some(line(comment)),
            (None, []) => None,
            (None, labels) => Some(line(labels.join(", "))),
        },
        points_to: relation.map(|it| it.to.clone()),
    }
}

pub fn index_facts(index: &Index) -> IndexFacts {
    let unique = match index.enforces {
        Some(Enforces::UniqueValues) => "unique ",
        Some(Enforces::Exclusion) | None => "",
    };
    IndexFacts {
        name: line(&index.name),
        definition: line(format!("{unique}{}", index.summary)),
        size: index.size_bytes.map(|bytes| size(bytes).into()),
        use_count: index.scans.map(|scans| use_count(scans, index)),
    }
}

fn use_count(Scans { count, since }: Scans, index: &Index) -> UseCount {
    match (count, index.enforces) {
        (0, None) => UseCount::Never(since.map(OffsetDateTime::date)),
        (_, Some(Enforces::UniqueValues | Enforces::Exclusion)) | (1.., None) => {
            UseCount::Times(short_count(count).into())
        }
    }
}

/// Each server of a cluster counts for itself.
pub fn never_used(since: Option<Date>) -> SharedString {
    let since = match since {
        Some(date) => format!("since statistics were reset on {}", long_date(date)),
        None => "since counting began".to_owned(),
    };
    format!("No query used it on this server {since}.").into()
}

/// Such as `1.2M rows, 412 MB`.
pub fn how_large(detail: &ObjectDetail, thing: &str) -> Option<SharedString> {
    let rows = detail.estimated_rows.map(|rows| match rows {
        1 => format!("1 {thing}"),
        rows => format!("{} {thing}s", short_count(rows)),
    });
    let parts: Vec<_> = rows
        .into_iter()
        .chain(detail.size_bytes.map(size))
        .collect();
    (!parts.is_empty()).then(|| parts.join(", ").into())
}

fn long_date(date: Date) -> String {
    format!("{} {} {}", date.day(), date.month(), date.year())
}
