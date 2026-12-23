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
