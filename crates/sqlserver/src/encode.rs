use datawicket_core::{text::write_text, value::Value};
use mssql_tds::datatypes::{sql_string::SqlString, sqltypes::SqlType};
use time::{format_description::BorrowedFormatItem, macros::format_description};

use crate::{error::SqlServerError, sql::text_literal};

const TIMESTAMP: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]");
const TIMESTAMP_TZ: &[BorrowedFormatItem<'_>] = format_description!(
    "[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]][offset_hour sign:mandatory]:[offset_minute]"
);
/// More characters than this need `nvarchar(max)`, which `object_id` does not take.
const MAX_SHORT_TEXT: usize = 4_000;

const NOT_A_VALUE: SqlServerError =
    SqlServerError::NotEditable("a value that SQL Server does not have");

/// How the server gets a value. It turns this into the type of the column by itself.
pub(crate) enum Encoded {
    Null,
    /// Of digits, so that it needs no quotes.
    Number(String),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
}

/// The opposite of `decode`.
pub(crate) fn encode(value: &Value) -> Result<Encoded, SqlServerError> {
    let text = match value {
        Value::Null => return Ok(Encoded::Null),
        Value::Bytes(bytes) => return Ok(Encoded::Bytes(bytes.clone())),
        Value::Bool(truth) => return Ok(Encoded::Number(i32::from(*truth).to_string())),
        Value::Int32(number) => return Ok(Encoded::Number(number.to_string())),
        Value::Int64(number) => return Ok(Encoded::Number(number.to_string())),
        Value::Decimal(number) if is_digits(number) => return Ok(Encoded::Number(number.clone())),
        Value::Double(number) if number.is_finite() => return Ok(Encoded::Float(*number)),
        Value::Double(_) | Value::ObjectId(_) | Value::Array(_) | Value::Document(_) => {
            return Err(NOT_A_VALUE);
        }
        // With a space instead of the `T`, a `datetime` depends on the user's language.
        Value::Timestamp(at) => at.format(TIMESTAMP).or(Err(NOT_A_VALUE))?,
        Value::TimestampTz(at) => at.format(TIMESTAMP_TZ).or(Err(NOT_A_VALUE))?,
        Value::Decimal(_)
        | Value::Text(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Json(_)
        | Value::Tagged { .. } => {
            let mut text = String::new();
            write_text(&mut text, value).or(Err(NOT_A_VALUE))?;
            text
        }
    };
    Ok(Encoded::Text(text))
}

/// Of a user's too, so it could hold anything.
fn is_digits(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_number =
        |digits: &str| !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    match digits.split_once('.') {
        Some((whole, part)) => is_number(whole) && is_number(part),
        None => is_number(digits),
    }
}

impl Encoded {
    pub(crate) fn literal(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Number(digits) => digits.clone(),
            // In quotes, because a `real` is not equal to the same text as a `float`.
            Self::Float(number) => format!("'{number:e}'"),
            Self::Text(text) => text_literal(text),
            Self::Bytes(bytes) => {
                let digits = bytes.iter().map(|byte| format!("{byte:02x}"));
                format!("0x{}", digits.collect::<String>())
            }
        }
    }

    pub(crate) fn parameter(self) -> SqlType {
        match self {
            Self::Null => SqlType::NVarchar(None, 1),
            Self::Float(number) => SqlType::Float(Some(number)),
            Self::Number(text) | Self::Text(text) => text_parameter(&text),
            Self::Bytes(bytes) => SqlType::VarBinaryMax(Some(bytes)),
        }
    }
}

pub(crate) fn text_parameter(text: &str) -> SqlType {
    let length = text.encode_utf16().count();
    let text = Some(SqlString::from_utf8_string(text.to_owned()));
    match length <= MAX_SHORT_TEXT {
        true => SqlType::NVarchar(text, 4_000),
        false => SqlType::NVarcharMax(text),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, datetime, time};
    use uuid::uuid;

    use super::*;

    #[test]
    fn literals() {
        for (value, literal) in [
            (Value::Null, "null"),
            (Value::Bool(true), "1"),
            (Value::Int64(-5), "-5"),
            (Value::Double(1e300), "'1e300'"),
            (Value::Double(0.1), "'1e-1'"),
            (Value::Decimal("-1.50".to_owned()), "-1.50"),
            (Value::Decimal("1; drop".to_owned()), "'1; drop'"),
            (Value::Text("it's".to_owned()), "'it''s'"),
            (Value::Text("é".to_owned()), "N'é'"),
            (Value::Bytes(vec![0, 255]), "0x00ff"),
            (Value::Date(date!(2024 - 02 - 29)), "'2024-02-29'"),
            (Value::Time(time!(23:59:59.0000001)), "'23:59:59.0000001'"),
            (
                Value::Timestamp(datetime!(2024-02-29 23:59:59.997)),
                "'2024-02-29T23:59:59.997'",
            ),
            (
                Value::TimestampTz(datetime!(2024-02-29 23:59 -03:30)),
                "'2024-02-29T23:59:00.0-03:30'",
            ),
            (
                Value::Uuid(uuid!("6f1c2f7e-0b1d-4b8e-9d5c-0a1b2c3d4e5f")),
                "'6f1c2f7e-0b1d-4b8e-9d5c-0a1b2c3d4e5f'",
            ),
        ] {
            assert_eq!(encode(&value).unwrap().literal(), literal);
        }
    }

    #[test]
    fn values_that_no_column_holds() {
        for value in [
            Value::Double(f64::NAN),
            Value::ObjectId([0; 12]),
            Value::Array(vec![]),
        ] {
            assert!(encode(&value).is_err());
        }
    }
}
