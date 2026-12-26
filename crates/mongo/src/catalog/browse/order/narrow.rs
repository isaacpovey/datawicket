//! The few documents that a page can be made of, in stages that an index answers.

use std::iter::successors;

use mongodb::bson::{Bson, Document, RawBsonRef, RawDocument, RawDocumentBuf, doc};

use super::{ByField, Direction, ID, Next, Order, Start, comes_after, matching};

/// The types that sort before null.
const BEFORE_NULL: [&str; 2] = ["minKey", "undefined"];

/// A command has some values up to three times, and the server takes at most 16 MB.
const MAX_VALUES_BYTES: usize = 1024 * 1024;

/// The documents with one value.
#[derive(Clone, Copy)]
pub(in crate::catalog::browse) struct Equals<'a> {
    pub value: &'a Bson,
    pub after_id: Option<&'a Bson>,
    pub limit: i64,
}

/// The values between two others, without these.
#[derive(Clone, Copy)]
pub(in crate::catalog::browse) struct Between<'a> {
    pub after: Option<&'a Bson>,
    pub before: Option<&'a Bson>,
}

/// The document in this place after a value, counted from 1.
pub(in crate::catalog::browse) struct Nth<'a> {
    pub after: Option<&'a Bson>,
    pub place: i64,
}

impl Order {
    /// `None` when an index cannot help. It takes the `0` in `a.0` for an item of an array too,
    /// and the key of a page does not.
    pub(in crate::catalog::browse) fn by_indexable_field(&self) -> Option<&ByField> {
        let is_number = |name: &str| name.bytes().all(|byte| byte.is_ascii_digit());
        match self {
            Self::ByField(field) => match field.next {
                Next::Key => (!field.path.split('.').any(is_number)).then_some(field),
                Next::Nothing | Next::Id => None,
            },
            Self::ById(_) | Self::AsItIs => None,
        }
    }
}

impl Start {
    pub(in crate::catalog::browse) fn can_narrow(&self) -> bool {
        self.after_key().is_none_or(|(value, id)| {
            let sent = RawDocumentBuf::try_from(&doc! { "value": value, "id": id });
            sent.is_ok_and(|sent| can_narrow(&sent))
        })
    }
}

/// Whether a command can ask for these values. The server uses no index to compare with an array
/// or `undefined`.
pub(in crate::catalog::browse) fn can_narrow(values: &RawDocument) -> bool {
    values.as_bytes().len() <= MAX_VALUES_BYTES
        && values.into_iter().all(|value| {
            value.is_ok_and(|(_, value)| {
                !matches!(value, RawBsonRef::Undefined | RawBsonRef::Array(_))
            })
        })
}

impl ByField {
    /// Sorted by `_id`, so that the server can choose between the index on that and the one on
    /// the field. With few different values only the first is fast, with many only the second.
    pub(in crate::catalog::browse) fn equal_to(&self, equals: Equals<'_>) -> Vec<Document> {
        let same = match *equals.value == Bson::Null {
            // Finds missing fields too, and MongoDB 6 would add `undefined`
            true => doc! { "$eq": null, "$not": { "$type": "undefined" } },
            false => doc! { "$eq": equals.value },
        };
        let after = equals
            .after_id
            .map(|id| matching(comes_after("$_id", id.clone(), self.direction)));
        [doc! { "$match": { &self.path: same } }]
            .into_iter()
            .chain(after)
            .chain([
                doc! { "$sort": { ID: self.direction.sign() } },
                doc! { "$limit": equals.limit },
            ])
            .collect()
    }

    pub(in crate::catalog::browse) fn between(&self, range: Between<'_>) -> Vec<Document> {
        let after = range.after.map(|value| self.beyond(value, self.direction));
        let before = range
            .before
            .map(|value| self.beyond(value, self.direction.opposite()));
        after.into_iter().chain(before).collect()
    }

    pub(in crate::catalog::browse) fn nth(&self, Nth { after, place }: Nth<'_>) -> Vec<Document> {
        let before = None;
        self.between(Between { after, before })
            .into_iter()
            .chain([
                doc! { "$sort": { &self.path: self.direction.sign() } },
                doc! { "$skip": place - 1 },
                doc! { "$limit": 1 },
            ])
            .collect()
    }

    fn beyond(&self, value: &Bson, direction: Direction) -> Document {
        match (value, direction) {
            // For `$lt` a missing field comes before null, but a sort takes them as equal
            (Bson::Null, Direction::Descending) => {
                doc! { "$match": { &self.path: { "$type": BEFORE_NULL.to_vec() } } }
            }
            (value, direction) => matching(comes_after(
                &format!("${}", self.path),
                value.clone(),
                direction,
            )),
        }
    }

    /// Whether the server reads in the order of an index, and no document has an array there.
    /// Such a document has several places in the index.
    pub(in crate::catalog::browse) fn is_order_of(&self, plan: &RawDocument) -> bool {
        // Around the stages when the server's newer engine runs them
        let plan = plan.get_document("queryPlan").unwrap_or(plan);
        let scan = successors(Some(plan), |stage| match stage.get_str("stage") {
            Ok("LIMIT" | "SKIP" | "FETCH") => stage.get_document("inputStage").ok(),
            Ok(_) | Err(_) => None,
        })
        .last();
        scan.filter(|stage| stage.get_str("stage").is_ok_and(|stage| stage == "IXSCAN"))
            .and_then(|scan| scan.get_document("multiKeyPaths").ok())
            .and_then(|arrays| arrays.get_array(&self.path).ok())
            .is_some_and(|arrays| arrays.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::browse::Sort;
    use mongodb::bson::{RawArrayBuf, rawdoc};

    use super::*;
    use crate::catalog::namespace::CollectionKind;

    #[test]
    fn a_plan_in_the_order_of_an_index_is_found_in_both_forms() {
        let sort = Sort {
            path: vec!["a".to_owned(), "b".to_owned()],
            descending: false,
        };
        let order = Order::of(Some(&sort), CollectionKind::Collection).unwrap();
        let field = order.by_indexable_field().unwrap();
        let scan = |arrays: &[&str]| rawdoc! { "stage": "IXSCAN", "multiKeyPaths": { "a.b": arrays.iter().copied().collect::<RawArrayBuf>() } };
        let above = |stage: &str, input| rawdoc! { "stage": stage, "inputStage": input };
        for (plan, expected) in [
            (above("LIMIT", above("FETCH", scan(&[]))), true),
            (above("LIMIT", above("FETCH", scan(&["a"]))), false),
            (above("SORT", above("FETCH", scan(&[]))), false),
            (rawdoc! { "stage": "COLLSCAN" }, false),
        ] {
            assert_eq!(field.is_order_of(&plan), expected, "{plan:?}");
            let newer = rawdoc! { "queryPlan": plan, "slotBasedPlan": {} };
            assert_eq!(field.is_order_of(&newer), expected, "{newer:?}");
        }
    }
}
