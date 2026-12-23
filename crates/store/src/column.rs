use std::time::Duration;

use rusqlite::{
    Error, Result,
    types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef},
};
use serde::{
    Serialize,
    de::{DeserializeOwned, IntoDeserializer, value},
};
use time::OffsetDateTime;

/// An id or a plain enum, saved as the bare text serde gives it. Any other spelling of the same
/// value is refused, because SQLite would count it as a different key.
pub(crate) struct Text<T>(pub T);

fn saved_text(value: &impl Serialize) -> serde_json::Result<String> {
    serde_json::to_value(value).and_then(serde_json::from_value)
}

impl<T: Serialize> ToSql for Text<T> {
    fn to_sql(&self, assign: Assign) -> Result<()> {
        assign.assign_transient_text(saved_text(&self.0).map_err(conversion_failure)?)
    }
}

impl<T: Serialize + DeserializeOwned> FromSql for Text<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        T::deserialize(IntoDeserializer::<value::Error>::into_deserializer(text))
            .ok()
            .filter(|value| saved_text(value).is_ok_and(|saved| saved == text))
            .map(Self)
            .ok_or_else(|| FromSqlError::other(UnexpectedText))
    }
}

/// Stands in for serde's own error, which quotes the saved text.
#[derive(Debug, thiserror::Error)]
#[error("unexpected text")]
struct UnexpectedText;

pub(crate) struct Json<T>(pub T);

impl<T: Serialize> ToSql for Json<T> {
    fn to_sql(&self, assign: Assign) -> Result<()> {
        assign.assign_transient_text(serde_json::to_string(&self.0).map_err(conversion_failure)?)
    }
}

impl<T: DeserializeOwned> FromSql for Json<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        serde_json::from_str(value.as_str()?)
            .map(Self)
            .map_err(|error| FromSqlError::other(UnexpectedJson(error.column())))
    }
}

/// For the same reason as [`UnexpectedText`].
#[derive(Debug, thiserror::Error)]
#[error("unexpected JSON at column {0}")]
struct UnexpectedJson(usize);

/// Whole nanoseconds since 1970 in UTC, so SQLite can compare and index it exactly.
pub(crate) struct Timestamp(pub OffsetDateTime);

impl ToSql for Timestamp {
    fn to_sql(&self, assign: Assign) -> Result<()> {
        let nanos = i64::try_from(self.0.unix_timestamp_nanos()).map_err(conversion_failure)?;
        assign.assign_int(nanos)
    }
}

impl FromSql for Timestamp {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        OffsetDateTime::from_unix_timestamp_nanos(value.as_i64()?.into())
            .map(Self)
            .map_err(FromSqlError::other)
    }
}

pub(crate) struct Millis(pub Duration);

impl ToSql for Millis {
    fn to_sql(&self, assign: Assign) -> Result<()> {
        assign.assign_int(i64::try_from(self.0.as_millis()).map_err(conversion_failure)?)
    }
}

impl FromSql for Millis {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        u64::column_result(value).map(|millis| Self(Duration::from_millis(millis)))
    }
}

fn conversion_failure(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::ToSqlConversionFailure(error.into())
}
