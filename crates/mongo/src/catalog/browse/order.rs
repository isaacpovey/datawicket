use datawicket_core::browse::{PageKey, Sort};
use mongodb::bson::{Bson, Document, RawDocument, doc};

use crate::{
    catalog::{error::CatalogError, namespace::CollectionKind},
    value::{to_bson, to_value},
};

pub(super) const ID: &str = "_id";
const DOCUMENT: &str = "document";
const KEY: &str = "key";

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Ascending,
    Descending,
}

/// How pages follow each other. Only an ordinary collection has an `_id` in every document
/// that no other document has.
pub(super) enum Order {
    ById(Direction),
    ByField(ByField),
    /// A view or a time series, in the order it has. There is no second page.
    AsItIs,
}

pub(super) struct ByField {
    path: String,
    direction: Direction,
    has_ids: bool,
}

/// The values of the last document of a page.
pub(super) enum Start {
    First,
    AfterId(Bson),
    AfterKey { key: Bson, id: Bson },
}

impl Direction {
    fn of(sort: &Sort) -> Self {
        match sort.descending {
            true => Self::Descending,
            false => Self::Ascending,
        }
    }

    pub(super) fn sign(self) -> i32 {
        match self {
            Self::Ascending => 1,
            Self::Descending => -1,
        }
    }

    fn follows(self) -> &'static str {
        match self {
            Self::Ascending => "$gt",
            Self::Descending => "$lt",
        }
    }
}

/// The field to sort by, as MongoDB names it.
pub(super) fn sort_path(sort: &Sort) -> Result<String, CatalogError> {
    let can_be_named =
        |name: &String| !name.is_empty() && !name.starts_with('$') && !name.contains(['.', '\0']);
    match sort.path.is_empty() || !sort.path.iter().all(can_be_named) {
        true => Err(CatalogError::NotSortable),
        false => Ok(sort.path.join(".")),
    }
}

impl Order {
    pub(super) fn of(sort: Option<&Sort>, kind: CollectionKind) -> Result<Self, CatalogError> {
        let has_ids = match kind {
            CollectionKind::Collection => true,
            CollectionKind::View | CollectionKind::TimeSeries => false,
        };
        let Some(sort) = sort else {
            return Ok(match has_ids {
                // Newest first, as ids usually start with the time
                true => Self::ById(Direction::Descending),
                false => Self::AsItIs,
            });
        };
        let path = sort_path(sort)?;
        let direction = Direction::of(sort);
        Ok(match has_ids && path == ID {
            true => Self::ById(direction),
            false => Self::ByField(ByField {
                path,
                direction,
                has_ids,
            }),
        })
    }

    pub(super) fn start(&self, after: Option<&PageKey>) -> Result<Start, CatalogError> {
        let Some(PageKey(values)) = after else {
            return Ok(Start::First);
        };
        let bson = |value| to_bson(value).or(Err(CatalogError::WrongPageKey));
        match (self, values.as_slice()) {
            (Self::AsItIs | Self::ByField(ByField { has_ids: false, .. }), []) => {
                Err(CatalogError::NothingToPageBy)
            }
            (Self::ById(_), [id]) => Ok(Start::AfterId(bson(id)?)),
            (Self::ByField(ByField { has_ids: true, .. }), [key, id]) => Ok(Start::AfterKey {
                key: bson(key)?,
                id: bson(id)?,
            }),
            _ => Err(CatalogError::WrongPageKey),
        }
    }

    /// Everything between the filter and the limit.
    pub(super) fn stages(&self, start: Start) -> Vec<Document> {
        match (self, start) {
            (Self::AsItIs, _) => vec![],
            (Self::ById(direction), start) => {
                let after = match start {
                    Start::AfterId(id) => Some(matching(comes_after("$_id", id, *direction))),
                    Start::First | Start::AfterKey { .. } => None,
                };
                let sort = doc! { "$sort": { ID: direction.sign() } };
                after.into_iter().chain([sort]).collect()
            }
            (Self::ByField(field), start) => field.stages(start),
        }
    }

    /// The document that the server put in its answer.
    pub(super) fn document<'a>(
        &self,
        answer: &'a RawDocument,
    ) -> Result<&'a RawDocument, CatalogError> {
        match self {
            Self::ById(_) | Self::AsItIs => Ok(answer),
            Self::ByField(_) => answer
                .get_document(DOCUMENT)
                .or(Err(CatalogError::Malformed)),
        }
    }

    /// Where the page after this answer starts. Empty when there is no way to ask for it.
    pub(super) fn key(&self, answer: &RawDocument) -> Result<PageKey, CatalogError> {
        let value = |document: &RawDocument, name: &str| match document.get(name) {
            Ok(Some(value)) => Ok(to_value(value)?),
            Ok(None) | Err(_) => Err(CatalogError::Malformed),
        };
        Ok(PageKey(match self {
            Self::AsItIs | Self::ByField(ByField { has_ids: false, .. }) => vec![],
            Self::ById(_) => vec![value(answer, ID)?],
            Self::ByField(ByField { has_ids: true, .. }) => {
                vec![value(answer, KEY)?, value(self.document(answer)?, ID)?]
            }
        }))
    }
}

impl ByField {
    /// A filter's `$gt` only finds values of the same type, and a sort has its own rules for
    /// arrays and missing fields. So each document gets one key, and both use that.
    fn stages(&self, start: Start) -> Vec<Document> {
        let sign = self.direction.sign();
        let keyed = doc! { "$replaceWith": { DOCUMENT: "$$ROOT", KEY: self.key() } };
        let id = format!("{DOCUMENT}.{ID}");
        let after = match start {
            Start::AfterKey { key, id: last } => {
                let is_same = doc! { "$eq": ["$key", { "$literal": key.clone() }] };
                let has_later_id = comes_after(&format!("${id}"), last, self.direction);
                Some(matching(doc! {
                    "$or": [
                        comes_after("$key", key, self.direction),
                        { "$and": [is_same, has_later_id] },
                    ],
                }))
            }
            Start::First | Start::AfterId(_) => None,
        };
        let sort = match self.has_ids {
            true => doc! { "$sort": { KEY: sign, id: sign } },
            false => doc! { "$sort": { KEY: sign } },
        };
        [keyed].into_iter().chain(after).chain([sort]).collect()
    }

    /// Null for a missing field, and the first of an array in this direction. A document around
    /// it keeps the server from sorting by what is inside the array.
    fn key(&self) -> Document {
        let first = doc! {
            "$first": { "$sortArray": { "input": "$$value", "sortBy": self.direction.sign() } },
        };
        doc! {
            "value": {
                "$let": {
                    "vars": { "value": format!("${}", self.path) },
                    "in": {
                        "$ifNull": [
                            { "$cond": [{ "$isArray": "$$value" }, first, "$$value"] },
                            null,
                        ],
                    },
                },
            },
        }
    }
}

/// Unlike in a filter, this compares values of any two types.
fn comes_after(field: &str, last: Bson, direction: Direction) -> Document {
    doc! { direction.follows(): [field, { "$literal": last }] }
}

fn matching(condition: Document) -> Document {
    doc! { "$match": { "$expr": condition } }
}
