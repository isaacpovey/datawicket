mod narrow;

use datawicket_core::browse::{PageKey, Sort};
use mongodb::bson::{Bson, Document, RawDocument, doc};

use crate::{
    catalog::{error::CatalogError, namespace::CollectionKind},
    value::{to_bson, to_value},
};

pub(super) use narrow::{Between, Equals, Nth, can_narrow};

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
    next: Next,
}

/// What says where the page after a document starts.
#[derive(Clone, Copy)]
enum Next {
    /// There is no second page.
    Nothing,
    /// The path is inside the `_id`, so that has the value too. A key with both could be larger
    /// than the server lets a document be.
    Id,
    Key,
}

/// The values of the last document of a page.
#[derive(Clone)]
pub(super) enum Start {
    First,
    AfterId(Bson),
    AfterKey { value: Bson, id: Bson },
}

impl Start {
    pub(super) fn after_key(&self) -> Option<(&Bson, &Bson)> {
        match self {
            Self::AfterKey { value, id } => Some((value, id)),
            Self::First | Self::AfterId(_) => None,
        }
    }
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

    fn opposite(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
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
    dotted(&sort.path).ok_or(CatalogError::NotSortable)
}

/// `None` for a field that a sort or a filter cannot name.
pub(super) fn dotted(path: &[String]) -> Option<String> {
    let can_be_named =
        |name: &String| !name.is_empty() && !name.starts_with('$') && !name.contains(['.', '\0']);
    (!path.is_empty() && path.iter().all(can_be_named)).then(|| path.join("."))
}

/// Newest first, as ids usually start with the time.
pub(super) fn order_at_first(kind: CollectionKind) -> Option<Sort> {
    match kind {
        CollectionKind::Collection => Some(Sort {
            path: vec![ID.to_owned()],
            descending: true,
        }),
        CollectionKind::View | CollectionKind::TimeSeries => None,
    }
}

impl Order {
    pub(super) fn of(sort: Option<&Sort>, kind: CollectionKind) -> Result<Self, CatalogError> {
        let at_first = order_at_first(kind);
        let has_ids = at_first.is_some();
        let Some(sort) = sort.or(at_first.as_ref()) else {
            return Ok(Self::AsItIs);
        };
        let path = sort_path(sort)?;
        let direction = Direction::of(sort);
        let next = match (has_ids, sort.path.as_slice()) {
            (false, _) => Next::Nothing,
            (true, [name]) if name == ID => return Ok(Self::ById(direction)),
            (true, [name, ..]) if name == ID => Next::Id,
            (true, _) => Next::Key,
        };
        Ok(Self::ByField(ByField {
            path,
            direction,
            next,
        }))
    }

    pub(super) fn start(&self, after: Option<&PageKey>) -> Result<Start, CatalogError> {
        let Some(PageKey(values)) = after else {
            return Ok(Start::First);
        };
        let bson = |value| to_bson(value).or(Err(CatalogError::WrongPageKey));
        match (self.next(), values.as_slice()) {
            (Next::Nothing, []) => Err(CatalogError::NothingToPageBy),
            (Next::Id, [id]) => Ok(Start::AfterId(bson(id)?)),
            (Next::Key, [value, id]) => Ok(Start::AfterKey {
                value: bson(value)?,
                id: bson(id)?,
            }),
            (Next::Nothing | Next::Id | Next::Key, _) => Err(CatalogError::WrongPageKey),
        }
    }

    fn next(&self) -> Next {
        match self {
            Self::AsItIs => Next::Nothing,
            Self::ById(_) => Next::Id,
            Self::ByField(field) => field.next,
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
                if field.next.has_ids() {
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
        match self.next() {
            Next::Key => true,
            Next::Nothing | Next::Id => false,
        }
    }

    /// Where the page after this one starts. Empty when there is no way to ask for it.
    pub(super) fn key(&self, last: Last<'_>) -> Result<PageKey, CatalogError> {
        let value = |document: &RawDocument, name: &str| match document.get(name) {
            Ok(Some(value)) => Ok(to_value(value)?),
            Ok(None) | Err(_) => Err(CatalogError::Malformed),
        };
        Ok(PageKey(match self.next() {
            Next::Nothing => vec![],
            Next::Id => vec![value(last.document, ID)?],
            Next::Key => {
                let key = last.key.ok_or(CatalogError::Malformed)?;
                vec![value(key, VALUE)?, value(key, LAST)?]
            }
        }))
    }
}

impl Next {
    fn has_ids(self) -> bool {
        match self {
            Self::Nothing => false,
            Self::Id | Self::Key => true,
        }
    }
}

impl ByField {
    /// A filter's `$gt` only finds values of the same type, and a sort has its own rules for
    /// arrays and missing fields. So each document gets one key, and both use that.
    fn sorted(&self, start: Start) -> Vec<Document> {
        let mut key = doc! { VALUE: self.sort_value() };
        if self.next.has_ids() {
            key.insert(LAST, format!("${ID}"));
        }
        let keyed = doc! { "$replaceWith": { DOCUMENT: "$$ROOT", KEY: key } };
        let after = match start {
            Start::AfterKey { value, id } => {
                let last = doc! { VALUE: value, LAST: id };
                Some(matching(comes_after("$key", last.into(), self.direction)))
            }
            Start::AfterId(id) => Some(matching(self.comes_after_id(id))),
            Start::First => None,
        };
        let sort = doc! { "$sort": { KEY: self.direction.sign() } };
        [keyed].into_iter().chain(after).chain([sort]).collect()
    }

    pub(super) fn sort_value(&self) -> Document {
        sort_value(&format!("${}", self.path), self.direction)
    }

    /// For a path inside the `_id`. The server takes the value out of the last one again.
    fn comes_after_id(&self, id: Bson) -> Document {
        let last = format!("$$last.{}", self.path);
        let key = doc! { VALUE: sort_value(&last, self.direction), LAST: "$$last._id" };
        doc! { "$let": {
            "vars": { "last": { "$literal": { ID: id } } },
            "in": { self.direction.follows(): ["$key", key] },
        } }
    }

    /// A key can be nearly as large as its document. As one result, the two could be more than
    /// the server lets a document be.
    fn results(&self) -> Vec<Document> {
        match self.next {
            Next::Key => vec![
                doc! { "$project": { "both": ["$document", "$key"] } },
                doc! { "$unwind": "$both" },
                doc! { "$replaceWith": "$both" },
            ],
            Next::Id | Next::Nothing => vec![doc! { "$replaceWith": "$document" }],
        }
    }
}

/// The value that the server would sort a document by: the first, in this direction, of all that
/// the path leads to. The path starts with a `$`.
fn sort_value(path: &str, direction: Direction) -> Document {
    let names: Vec<_> = path.split('.').collect();
    let (first, rest) = (names[0], &names[1..]);
    let empty = |left: usize| match left {
        0 => Bson::Undefined,
        _ => Bson::Null,
    };
    let start = every(first, &empty(rest.len()));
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
