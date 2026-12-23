use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime, PrimitiveDateTime, Time};
use uuid::Uuid;

/// One cell or one document field. Nothing here loses precision: decimals stay text,
/// and anything without its own variant is `Tagged` with the engine's type name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Null,
    Bool(bool),
    Int32(i32),
    Int64(i64),
    Double(f64),
    Decimal(String),
    Text(String),
    Bytes(Vec<u8>),
    Uuid(Uuid),
    Date(Date),
    Time(Time),
    Timestamp(PrimitiveDateTime),
    TimestampTz(OffsetDateTime),
    Json(String),
    ObjectId([u8; 12]),
    Array(Vec<Value>),
    /// Field order is meaningful in BSON, so this is a list and not a map.
    Document(Vec<(String, Value)>),
    Tagged {
        type_name: String,
        text: String,
    },
}

impl Value {
    /// Roughly how many bytes this takes in memory.
    pub fn size(&self) -> usize {
        let content = match self {
            Self::Null
            | Self::Bool(_)
            | Self::Int32(_)
            | Self::Int64(_)
            | Self::Double(_)
            | Self::Uuid(_)
            | Self::Date(_)
            | Self::Time(_)
            | Self::Timestamp(_)
            | Self::TimestampTz(_)
            | Self::ObjectId(_) => 0,
            Self::Decimal(text) | Self::Text(text) | Self::Json(text) => text.len(),
            Self::Bytes(bytes) => bytes.len(),
            Self::Array(items) => items.iter().map(Self::size).sum(),
            Self::Document(fields) => fields
                .iter()
                .map(|(name, field)| size_of::<String>() + name.len() + field.size())
                .sum(),
            Self::Tagged { type_name, text } => type_name.len() + text.len(),
        };
        size_of::<Self>() + content
    }
}
