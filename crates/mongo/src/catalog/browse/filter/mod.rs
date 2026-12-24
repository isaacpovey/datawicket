//! Reads what somebody typed into a filter box: JSON, or the literals that mongosh has for the
//! types JSON lacks. It is data from the first character to the last. Nothing runs it.

mod call;
mod scan;
#[cfg(test)]
mod tests;

pub(crate) use call::{Call as Literal, literal};
use datawicket_core::engine::EngineError;
use mongodb::bson::{Bson, Document};

use scan::Scanner;

/// Room for a list of thousands of ids.
const MAX_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum Problem {
    #[error("the filter is too long")]
    TooLong,
    #[error("the filter is nested too deeply")]
    TooDeep,
    #[error("a filter is written as {{ field: value }}")]
    NotADocument,
    #[error("this is not something a filter can hold")]
    Unexpected,
    #[error("a filter cannot run code")]
    NotALiteral,
    #[error("this type does not take that value")]
    BadArgument,
    #[error("this field is here twice")]
    RepeatedField,
    #[error("a script cannot have a field with this name")]
    ForbiddenField,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{problem}")]
pub(crate) struct FilterError {
    pub(super) problem: Problem,
    /// A byte offset into what was typed.
    pub(super) at: usize,
}

impl From<FilterError> for EngineError {
    fn from(error: FilterError) -> Self {
        Self::Query {
            message: error.to_string(),
            code: None,
            position: Some(error.at),
        }
    }
}

pub(super) fn parse(typed: &str) -> Result<Document, FilterError> {
    if typed.len() > MAX_BYTES {
        let problem = Problem::TooLong;
        return Err(FilterError { problem, at: 0 });
    }
    Scanner::of(typed).only_document()
}

/// Reads one value, with the literals that a filter can hold. The error is the byte where it
/// stopped making sense.
pub(crate) fn only_value(typed: &str) -> Result<Bson, usize> {
    Scanner::of(typed).only_value().map_err(|error| error.at)
}

/// Reads the values in the brackets that `typed` starts with, such as the arguments of a call.
/// Also gives what comes after them. `None` when there is anything but values.
pub(crate) fn bracketed(typed: &str) -> Option<(Vec<Bson>, &str)> {
    (typed.len() <= MAX_BYTES).then(|| Scanner::of(typed).bracketed().ok())?
}
