//! Type names of the BSON types that have no `Value` variant.

pub(super) const REGEX: &str = "regex";
pub(super) const TIMESTAMP: &str = "timestamp";
pub(super) const CODE: &str = "code";
pub(super) const CODE_WITH_SCOPE: &str = "codeWithScope";
pub(super) const SYMBOL: &str = "symbol";
pub(super) const MIN_KEY: &str = "minKey";
pub(super) const MAX_KEY: &str = "maxKey";
pub(super) const UNDEFINED: &str = "undefined";
pub(super) const DB_POINTER: &str = "dbPointer";
pub(super) const BINARY: &str = "binary";
/// A date outside the years `Value` can hold, in milliseconds since 1970.
pub(super) const DATE: &str = "date";
/// A decimal whose text would not give the same bytes back.
pub(super) const DECIMAL: &str = "decimal128";
/// What a script calls its regular expressions. Never comes from the server.
pub(super) const SCRIPT_REGEX: &str = "RegExp";
/// A whole number that a script wants stored as a double. Never comes from the server.
pub(crate) const DOUBLE: &str = "double";
