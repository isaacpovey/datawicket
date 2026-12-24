use datawicket_core::{
    browse::Sort,
    catalog::{Field, IndexKey, ObjectDetail, PathKind},
};

use crate::tree::is_understood_in_path;

/// Sorting this many rows without an index takes seconds.
const LARGE: u64 = 100_000;

/// Up, then down, then as the rows come.
pub fn turned(sort: Option<&Sort>, path: Vec<String>) -> Option<Sort> {
    let descending = match sort {
        Some(sort) if sort.path == path && sort.descending => return None,
        Some(sort) if sort.path == path => true,
        Some(_) | None => false,
    };
    Some(Sort { path, descending })
}

/// How many rows the server would have to put in order itself, when that is a lot of them.
pub fn slow_to_sort(detail: &ObjectDetail, path: &[String]) -> Option<u64> {
    let rows = detail.estimated_rows.filter(|rows| *rows > LARGE)?;
    let name = path.join(".");
    let starts_with_it = |index: &datawicket_core::catalog::Index| {
        let first = index.keys.first();
        let is_first = matches!(first, Some(IndexKey::Field(field)) if *field == name);
        is_first && index.usable && !index.partial
    };
    let indexes = detail.indexes.as_deref().unwrap_or_default();
    (!indexes.iter().any(starts_with_it)).then_some(rows)
}

/// Whether a query can name it.
pub fn can_be_named(field: &Field) -> bool {
    let has_one_name = match field.path_kind {
        PathKind::OneField => true,
        PathKind::MergedNames => false,
    };
    has_one_name && field.path.iter().all(|name| is_understood_in_path(name))
}

#[cfg(test)]
mod tests {
    use datawicket_core::catalog::{Index, ObjectKind, ObjectRef, TypeShare};

    use super::*;

    fn detail(rows: u64, indexes: Vec<Index>) -> ObjectDetail {
        ObjectDetail {
            object: ObjectRef {
                kind: ObjectKind::Table,
                path: vec!["orders".to_owned()],
            },
            estimated_rows: Some(rows),
            size_bytes: None,
            comment: None,
            fields: vec![],
            indexes: Some(indexes),
            relations: vec![],
            constraints: vec![],
            sampled_documents: None,
        }
    }

    fn index(keys: &[&str]) -> Index {
        Index {
            name: String::new(),
            definition: String::new(),
            summary: String::new(),
            keys: keys
                .iter()
                .map(|it| IndexKey::Field((*it).to_owned()))
                .collect(),
            enforces: None,
            usable: true,
            partial: false,
            size_bytes: None,
            scans: None,
        }
    }

    #[test]
    fn a_header_sorts_up_then_down_then_not_at_all() {
        let path = |name: &str| vec![name.to_owned()];
        let up = turned(None, path("id"));
        assert!(up.as_ref().is_some_and(|sort| !sort.descending));
        let down = turned(up.as_ref(), path("id"));
        assert!(down.as_ref().is_some_and(|sort| sort.descending));
        assert_eq!(turned(down.as_ref(), path("id")), None);
        let other = turned(down.as_ref(), path("status"));
        assert_eq!(
            other.map(|it| (it.path, it.descending)),
            Some((path("status"), false))
        );
    }

    #[test]
    fn only_a_large_table_without_a_fitting_index_is_slow_to_sort() {
        let path = ["price".to_owned(), "total".to_owned()];
        let partial = Index {
            partial: true,
            ..index(&["price.total"])
        };
        for (rows, index, expected) in [
            (LARGE, index(&["id"]), None),
            (LARGE + 1, index(&["id"]), Some(LARGE + 1)),
            (LARGE + 1, index(&["id", "price.total"]), Some(LARGE + 1)),
            (LARGE + 1, index(&["price.total", "id"]), None),
            (LARGE + 1, partial, Some(LARGE + 1)),
        ] {
            assert_eq!(slow_to_sort(&detail(rows, vec![index]), &path), expected);
        }
    }

    #[test]
    fn a_field_is_sorted_by_only_when_a_query_can_name_it() {
        let field = |path: &[&str], path_kind| Field {
            path: path.iter().map(|it| (*it).to_owned()).collect(),
            path_kind,
            types: Vec::<TypeShare>::new(),
            nullable: false,
            default: None,
            in_primary_key: false,
            presence: 1.,
            mixed: None,
            examples: vec![],
            range: None,
            allowed_values: vec![],
            comment: None,
        };
        for (path, kind, expected) in [
            (&["price", "total"][..], PathKind::OneField, true),
            (&["price", "total"], PathKind::MergedNames, false),
            (&["a.b"], PathKind::OneField, false),
            (&["$a"], PathKind::OneField, false),
            (&[""], PathKind::OneField, false),
        ] {
            assert_eq!(can_be_named(&field(path, kind)), expected);
        }
    }
}
