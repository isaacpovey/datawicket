use std::{collections::BTreeMap, sync::Arc};

use datawicket_core::catalog::{CatalogObject, ObjectKind};
use gpui::SharedString;

use crate::console::short_count;

/// What an open connection has to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents {
    Loading,
    NeedsAwsSignIn,
    WaitingForBrowser,
    NeedsPassword,
    Listed(Vec<Object>),
    /// From before a change, because listing it again failed.
    Outdated(Vec<Object>, SharedString),
    Failed(SharedString),
}

impl Contents {
    /// A failure never takes a list away.
    pub fn instead_of(self, before: Option<Self>) -> Self {
        match (before, self) {
            (Some(Self::Listed(objects) | Self::Outdated(objects, _)), Self::Failed(reason)) => {
                Self::Outdated(objects, reason)
            }
            (_, now) => now,
        }
    }
}

/// A table, view or collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    /// Different for every object of a connection, unlike the names.
    pub path: Arc<[String]>,
    pub kind: ObjectKind,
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
                kind: object.object.kind,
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
