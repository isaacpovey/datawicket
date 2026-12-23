use datawicket_core::browse::{PageKey, Sort};
use mongodb::bson::{Bson, Document, RawDocument, doc};

use crate::{
    catalog::{error::CatalogError, namespace::CollectionKind},
    value::{to_bson, to_value},
};

const ID: &str = "_id";
const DOCUMENT: &str = "document";
const KEY: &str = "key";
/// What the key holds. A document around them keeps the server from sorting by what is inside
/// an array.
const VALUE: &str = "value";
const LAST: &str = "id";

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
    AfterKey { value: Bson, id: Bson },
}

/// What a page ends with.
#[derive(Clone, Copy)]
pub(super) struct Last<'a> {
    pub document: &'a RawDocument,
    pub key: Option<&'a RawDocument>,
}

impl Direction {
    fn of(sort: &Sort) -> Self {
        match sort.descending {
            true => Self::Descending,
            false => Self::Ascending,
        }
    }

    fn sign(self) -> i32 {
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
fn sort_path(sort: &Sort) -> Result<String, CatalogError> {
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
            (Self::ByField(ByField { has_ids: true, .. }), [value, id]) => Ok(Start::AfterKey {
                value: bson(value)?,
                id: bson(id)?,
            }),
            (Self::AsItIs | Self::ById(_) | Self::ByField(_), _) => Err(CatalogError::WrongPageKey),
        }
    }

    /// As `sort()` takes it in a script. `None` when there is nothing to sort by.
    pub(super) fn sort(&self) -> Option<Document> {
        match self {
            Self::AsItIs => None,
            Self::ById(direction) => Some(doc! { ID: direction.sign() }),
            Self::ByField(field) => {
                let sign = field.direction.sign();
                let mut sort = doc! { &field.path: sign };
                if field.has_ids {
                    sort.insert(ID, sign);
                }
                Some(sort)
            }
        }
    }

    /// Everything after the filter.
    pub(super) fn stages(&self, start: Start, limit: i64) -> Vec<Document> {
        let limit = doc! { "$limit": limit };
        match (self, start) {
            (Self::AsItIs, _) => vec![limit],
            (Self::ById(direction), start) => {
                let after = match start {
                    Start::AfterId(id) => Some(matching(comes_after("$_id", id, *direction))),
                    Start::First | Start::AfterKey { .. } => None,
                };
                let sort = doc! { "$sort": { ID: direction.sign() } };
                after.into_iter().chain([sort, limit]).collect()
            }
            (Self::ByField(field), start) => {
                let sorted = field.sorted(start).into_iter();
                sorted.chain([limit]).chain(field.results()).collect()
            }
        }
    }

    /// Whether each document is followed by its key, as a result of its own.
    pub(super) fn sends_keys(&self) -> bool {
        match self {
            Self::ByField(field) => field.has_ids,
            Self::ById(_) | Self::AsItIs => false,
        }
    }

    /// Where the page after this one starts. Empty when there is no way to ask for it.
    pub(super) fn key(&self, last: Last<'_>) -> Result<PageKey, CatalogError> {
        let value = |document: &RawDocument, name: &str| match document.get(name) {
            Ok(Some(value)) => Ok(to_value(value)?),
            Ok(None) | Err(_) => Err(CatalogError::Malformed),
        };
        Ok(PageKey(match self {
            Self::AsItIs | Self::ByField(ByField { has_ids: false, .. }) => vec![],
            Self::ById(_) => vec![value(last.document, ID)?],
            Self::ByField(ByField { has_ids: true, .. }) => {
                let key = last.key.ok_or(CatalogError::Malformed)?;
                vec![value(key, VALUE)?, value(key, LAST)?]
            }
        }))
    }
}

impl ByField {
    /// A filter's `$gt` only finds values of the same type, and a sort has its own rules for
    /// arrays and missing fields. So each document gets one key, and both use that.
    fn sorted(&self, start: Start) -> Vec<Document> {
        let mut key = doc! { VALUE: sort_value(&self.path, self.direction) };
        if self.has_ids {
            key.insert(LAST, format!("${ID}"));
        }
        let keyed = doc! { "$replaceWith": { DOCUMENT: "$$ROOT", KEY: key } };
        let after = match start {
            Start::AfterKey { value, id } => {
                let last = doc! { VALUE: value, LAST: id };
                Some(matching(comes_after("$key", last.into(), self.direction)))
            }
            Start::First | Start::AfterId(_) => None,
        };
        let sort = doc! { "$sort": { KEY: self.direction.sign() } };
        [keyed].into_iter().chain(after).chain([sort]).collect()
    }

    /// A key can be nearly as large as its document. As one result, the two could be more than
    /// the server lets a document be.
    fn results(&self) -> Vec<Document> {
        match self.has_ids {
            true => vec![
                doc! { "$project": { "both": ["$document", "$key"] } },
                doc! { "$unwind": "$both" },
                doc! { "$replaceWith": "$both" },
            ],
            false => vec![doc! { "$replaceWith": "$document" }],
        }
    }
}

/// The value that the server would sort a document by: the first, in this direction, of all that
/// the path leads to.
fn sort_value(path: &str, direction: Direction) -> Document {
    let names: Vec<_> = path.split('.').collect();
    let (first, rest) = (names[0], &names[1..]);
    let empty = |left: usize| match left {
        0 => Bson::Undefined,
        _ => Bson::Null,
    };
    let start = every(&format!("${first}"), &empty(rest.len()));
    let values = rest
        .iter()
        .enumerate()
        .fold(start, |values, (index, name)| {
            let inside =
                doc! { "$cond": [{ "$isArray": "$$this" }, "$$REMOVE", format!("$$this.{name}")] };
            let found = every("$$found", &empty(rest.len() - 1 - index));
            doc! { "$reduce": {
                "input": values,
                "initialValue": [],
                "in": { "$concatArrays": [
                    "$$value",
                    { "$let": { "vars": { "found": inside }, "in": found } },
                ] },
            } }
        });
    doc! { "$first": { "$sortArray": { "input": values, "sortBy": direction.sign() } } }
}

/// The items of an array, or the one value there is. A missing value sorts as null. So does an
/// empty array, but at the end of a path it sorts before null, as undefined does.
fn every(value: &str, empty: &Bson) -> Document {
    doc! { "$cond": [
        { "$isArray": value },
        { "$cond": [{ "$eq": [value, []] }, [{ "$literal": empty }], value] },
        [{ "$cond": [{ "$eq": [{ "$type": value }, "missing"] }, null, value] }],
    ] }
}

/// Unlike in a filter, this compares values of any two types.
fn comes_after(field: &str, last: Bson, direction: Direction) -> Document {
    doc! { direction.follows(): [field, { "$literal": last }] }
}

fn matching(condition: Document) -> Document {
    doc! { "$match": { "$expr": condition } }
}
