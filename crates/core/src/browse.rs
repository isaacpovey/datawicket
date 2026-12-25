use std::num::NonZeroU32;

use crate::{catalog::ObjectRef, engine::Column, value::Value};

/// One page of a table or collection.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowseRequest {
    pub object: ObjectRef,
    /// A SQL condition or a MongoDB filter, as typed. Engines parse it and refuse
    /// anything that is not a single expression.
    pub filter: Option<String>,
    pub sort: Option<Sort>,
    pub after: Option<PageKey>,
    pub limit: NonZeroU32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub path: Vec<String>,
    pub descending: bool,
}

/// The sort and key values of the last row. Only the engine that made it reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct PageKey(pub Vec<Value>);

#[derive(Debug, Clone)]
pub struct Page {
    pub content: PageContent,
    pub next: Option<PageKey>,
    /// What rows are sorted by when a request says nothing about it. Of a key with several parts
    /// only the first. `None` when they come in no order.
    pub order_at_first: Option<Sort>,
}

#[derive(Debug, Clone)]
pub enum PageContent {
    Rows {
        columns: Vec<Column>,
        rows: Vec<Vec<Value>>,
    },
    Documents(Vec<Value>),
}

/// Like a [`BrowseRequest`], for the number of rows on all its pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountRequest {
    pub object: ObjectRef,
    pub filter: Option<String>,
}

/// Asks for a filter that [`BrowseRequest::filter`] takes, such as one made from a cell.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterRequest {
    /// A filter that must hold too, as typed.
    pub within: Option<String>,
    /// All of these must hold.
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub path: Vec<String>,
    pub test: Test,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    /// Equal the way the database compares. In MongoDB, null also finds documents without the
    /// field, and any other value also finds arrays that hold it.
    Is(Value),
    /// Every row that [`Self::Is`] leaves out, so also those where the field is null or missing.
    IsNot(Value),
    /// Any of these types, by the names in a collection's schema.
    HasType(Vec<String>),
}
