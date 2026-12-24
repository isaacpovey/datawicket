use std::{collections::BTreeMap, sync::Arc};

use datawicket_core::catalog::{CatalogObject, ObjectKind};
use gpui::SharedString;

/// What an open connection has to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents {
    Loading,
    NeedsAwsSignIn,
    Listed(Vec<Object>),
    Failed(SharedString),
}

/// A table, view or collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    /// Different for every object of a connection, unlike the names.
    pub path: Arc<[String]>,
    pub name: SharedString,
    pub full_name: SharedString,
    pub estimated_rows: Option<SharedString>,
}

/// In the order the engine gives them. The name alone, unless two objects share it.
pub fn objects(catalog: &[CatalogObject]) -> Vec<Object> {
    let listed: Vec<_> = catalog
        .iter()
        .filter(|it| holds_rows(it.object.kind))
        .collect();
    let mut uses = BTreeMap::<&str, usize>::new();
    for object in &listed {
        *uses.entry(last_part(object)).or_default() += 1;
    }
    listed
        .into_iter()
        .map(|object| {
            let path = &object.object.path;
            let name = last_part(object);
            let name = match uses.get(name) {
                Some(2..) => path[path.len().saturating_sub(2)..].join("."),
                Some(_) | None => name.to_owned(),
            };
            Object {
                path: path.as_slice().into(),
                name: name.into(),
                full_name: path.join(".").into(),
                estimated_rows: object.estimated_rows.map(|rows| short_count(rows).into()),
            }
        })
        .collect()
}

fn last_part(object: &CatalogObject) -> &str {
    object.object.path.last().map_or("", String::as_str)
}

pub fn holds_rows(kind: ObjectKind) -> bool {
    match kind {
        ObjectKind::Table
        | ObjectKind::View
        | ObjectKind::MaterializedView
        | ObjectKind::Collection => true,
        ObjectKind::Database | ObjectKind::Schema | ObjectKind::Function | ObjectKind::Type => {
            false
        }
    }
}

/// Two digits that count, such as `2.1k`, `84k` or `4.8M`.
fn short_count(number: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1_000_000_000_000, "T"),
        (1_000_000_000, "B"),
        (1_000_000, "M"),
        (1_000, "k"),
    ];
    let unit = UNITS.into_iter().find(|(size, _)| number >= *size);
    let Some((size, unit)) = unit else {
        return number.to_string();
    };
    match (number / size, number / (size / 10) % 10) {
        (whole @ 0..10, tenths @ 1..) => format!("{whole}.{tenths}{unit}"),
        (whole, _) => format!("{whole}{unit}"),
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::catalog::ObjectRef;

    use super::*;

    fn object(kind: ObjectKind, path: &[&str]) -> CatalogObject {
        CatalogObject {
            object: ObjectRef {
                kind,
                path: path.iter().map(|part| (*part).to_owned()).collect(),
            },
            estimated_rows: Some(2_100),
            size_bytes: None,
        }
    }

    #[test]
    fn counts_are_short() {
        for (number, expected) in [
            (0, "0"),
            (36, "36"),
            (999, "999"),
            (1_000, "1k"),
            (2_149, "2.1k"),
            (9_999, "9.9k"),
            (84_321, "84k"),
            (999_999, "999k"),
            (1_200_000, "1.2M"),
            (4_800_000_000, "4.8B"),
            (u64::MAX, "18446744T"),
        ] {
            assert_eq!(short_count(number), expected);
        }
    }

    #[test]
    fn only_what_holds_rows_is_listed() {
        let kinds = [
            (ObjectKind::Database, false),
            (ObjectKind::Schema, false),
            (ObjectKind::Table, true),
            (ObjectKind::View, true),
            (ObjectKind::MaterializedView, true),
            (ObjectKind::Function, false),
            (ObjectKind::Type, false),
            (ObjectKind::Collection, true),
        ];
        for (kind, expected) in kinds {
            let listed = objects(&[object(kind, &["shop", "public", "orders"])]);
            assert_eq!(!listed.is_empty(), expected, "{kind:?}");
        }
    }

    #[test]
    fn a_name_two_objects_share_says_where_each_is() {
        let table = |path: &[&str]| object(ObjectKind::Table, path);
        let names: Vec<_> = objects(&[
            table(&["shop", "public", "orders"]),
            table(&["shop", "archive", "orders"]),
            table(&["shop", "public", "customers"]),
            table(&["lonely"]),
        ])
        .into_iter()
        .map(|object| (object.name, object.full_name))
        .collect();
        assert_eq!(
            names,
            [
                ("public.orders", "shop.public.orders"),
                ("archive.orders", "shop.archive.orders"),
                ("customers", "shop.public.customers"),
                ("lonely", "lonely"),
            ]
            .map(|(name, full_name)| (name.into(), full_name.into()))
        );
    }
}
