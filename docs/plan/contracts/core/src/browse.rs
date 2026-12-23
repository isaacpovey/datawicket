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
}

#[derive(Debug, Clone)]
pub enum PageContent {
    Rows {
        columns: Vec<Column>,
        rows: Vec<Vec<Value>>,
    },
    Documents(Vec<Value>),
}
