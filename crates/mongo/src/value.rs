mod decode;
mod encode;
mod extended;
mod shell;
mod tag;
#[cfg(test)]
mod tests;

pub(crate) use decode::utc;
pub use extended::to_extended_json;
pub use shell::{field_name_text, to_shell_text};
pub(crate) use shell::{is_listed_first, plain_name, quoted, shown};
pub(crate) use tag::DOUBLE;

use datawicket_core::value::Value;
use mongodb::bson::{Bson, RawBson, RawBsonRef};

use crate::catalog::only_value;

/// The server refuses anything nested deeper than this.
const MAX_DEPTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValueError {
    #[error("the server sent a malformed document")]
    Malformed,
    #[error("documents are nested more than {MAX_DEPTH} levels deep")]
    TooDeep,
    #[error("a document holds the same field name twice")]
    RepeatedField,
    #[error("MongoDB has no {0} type")]
    NoBsonType(&'static str),
    #[error("not a valid {0}")]
    InvalidText(String),
    #[error("MongoDB keeps dates to the millisecond")]
    TooPrecise,
    #[error("the shell has no date this far from 1970")]
    NoShellDate,
    #[error("mongosh would change the order of the fields")]
    NoShellOrder,
    #[error("a value cannot have what is at character {0}")]
    NotAValue(usize),
}

/// Reads the bytes the server sent. `Bson` has already lost repeated field names, and building
/// one follows nesting as deep as a hostile server cares to go.
pub fn to_value(bson: RawBsonRef<'_>) -> Result<Value, ValueError> {
    Depth(0).decode(bson)
}

/// Reads what [`to_shell_text`] writes, and JSON. Nothing runs it.
pub fn from_shell_text(typed: &str) -> Result<Value, ValueError> {
    let bson =
        only_value(typed).map_err(|at| ValueError::NotAValue(typed[..at].chars().count() + 1))?;
    sent_value(&bson)
}

/// For what did not come from the server, but was made here to be sent there.
pub(crate) fn sent_value(sent: &Bson) -> Result<Value, ValueError> {
    let sent = RawBson::try_from(sent.clone()).or(Err(ValueError::Malformed))?;
    to_value(sent.as_raw_bson_ref())
}

pub fn to_bson(value: &Value) -> Result<Bson, ValueError> {
    Depth(0).encode(value)
}

/// How many documents and arrays surround a value.
#[derive(Clone, Copy)]
struct Depth(usize);

impl Depth {
    fn deeper(self) -> Result<Self, ValueError> {
        match self.0 {
            MAX_DEPTH.. => Err(ValueError::TooDeep),
            depth => Ok(Self(depth + 1)),
        }
    }
}
