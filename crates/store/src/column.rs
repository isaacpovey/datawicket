use std::time::Duration;

use rusqlite::{
    Error, Result,
    types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef},
};
use serde::{
    Serialize,
    de::{DeserializeOwned, IntoDeserializer, value},
};

/// An id or a plain enum, saved as the bare text serde gives it.
pub(crate) struct Text<T>(pub T);

impl<T: Serialize> ToSql for Text<T> {
    fn to_sql(&self, assign: Assign) -> Result<()> {
        let json = serde_json::to_string(&self.0).map_err(conversion_failure)?;
        assign.assign_transient_text(json.trim_matches('"'))
    }
}

impl<T: DeserializeOwned> FromSql for Text<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        T::deserialize(IntoDeserializer::<value::Error>::into_deserializer(text))
            .map(Self)
            .map_err(FromSqlError::other)
    }
}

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
