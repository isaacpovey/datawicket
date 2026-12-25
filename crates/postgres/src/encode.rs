use datawicket_core::value::Value;

use crate::{
    decode::{DATE, TIME, TIMESTAMP, TIMESTAMP_TZ},
    error::PostgresError,
};

/// The text the server reads a value from, and `None` for null. The opposite of `decode`.
pub(crate) fn encode(value: &Value) -> Result<Option<String>, PostgresError> {
    let text = match value {
        Value::Null => return Ok(None),
        Value::Bool(value) => value.to_string(),
        Value::Int32(value) => value.to_string(),
        Value::Int64(value) => value.to_string(),
        Value::Double(value) => value.to_string(),
        Value::Decimal(text) | Value::Text(text) | Value::Json(text) => text.clone(),
        Value::Tagged { text, .. } => text.clone(),
        Value::Bytes(bytes) => {
            let digits = bytes.iter().map(|byte| format!("{byte:02x}"));
            format!("\\x{}", digits.collect::<String>())
        }
        Value::Uuid(uuid) => uuid.to_string(),
        Value::Date(date) => date.format(DATE).or(Err(NOT_A_VALUE))?,
        Value::Time(time) => time.format(TIME).or(Err(NOT_A_VALUE))?,
        Value::Timestamp(time) => time.format(TIMESTAMP).or(Err(NOT_A_VALUE))?,
        Value::TimestampTz(time) => time.format(TIMESTAMP_TZ).or(Err(NOT_A_VALUE))?,
        Value::Array(items) => array(items)?,
        Value::ObjectId(_) | Value::Document(_) => return Err(NOT_A_VALUE),
    };
    Ok(Some(text))
}

const NOT_A_VALUE: PostgresError = PostgresError::NotEditable("a value Postgres does not have");

fn array(items: &[Value]) -> Result<String, PostgresError> {
    let encoded = items.iter().map(item).collect::<Result<Vec<_>, _>>()?;
    Ok(format!("{{{}}}", encoded.join(delimiter(items))))
}

/// `box` is the only built-in type that needs another one, because its text has commas.
fn delimiter(items: &[Value]) -> &'static str {
    let is_box =
        |item: &Value| matches!(item, Value::Tagged { type_name, .. } if type_name == "box");
    if items.iter().any(is_box) { ";" } else { "," }
}

fn item(item: &Value) -> Result<String, PostgresError> {
    let text = encode(item)?;
    Ok(match (item, text) {
        (_, None) => "NULL".to_owned(),
        (Value::Array(_), Some(array)) => array,
        (_, Some(text)) => {
            format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
        }
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::{any, proptest};
    use tokio_postgres::types::Type;

    use super::*;
    use crate::decode::decode;

    #[test]
    fn what_was_decoded_encodes_to_the_same_value() {
        for (ty, text) in [
            (Type::INT4, "-2147483648"),
            (Type::INT8, "9223372036854775807"),
            (Type::FLOAT4, "0.1"),
            (Type::FLOAT8, "1e+300"),
            (Type::FLOAT8, "-Infinity"),
            (Type::NUMERIC, "1.500"),
            (Type::TEXT, "it's \\ \"quoted\""),
            (Type::BYTEA, "\\x00ff"),
            (Type::JSON, "{\"a\":  1}"),
            (Type::UUID, "6f1c2f7e-0b1d-4b8e-9d5c-0a1b2c3d4e5f"),
            (Type::DATE, "2024-02-29"),
            (Type::DATE, "infinity"),
            (Type::TIME, "23:59:59.000001"),
            (Type::TIMESTAMP, "2024-02-29 23:59:59"),
            (Type::TIMESTAMPTZ, "1890-01-01 00:00:00.5-04:56:02"),
            (Type::TEXT_ARRAY, r#"{"a,b",NULL,"NULL","","\\\"}"}"#),
            (Type::BYTEA_ARRAY, r#"{"\\x00"}"#),
            (Type::INT4_ARRAY, "{{1,2},{3,NULL}}"),
            (Type::BOX_ARRAY, "{(1,1),(0,0);(2,2),(1,1)}"),
        ] {
            let value = decode(&ty, text);
            let encoded = encode(&value).unwrap().unwrap();
            assert_eq!(decode(&ty, &encoded), value, "{text} became {encoded}");
        }
    }

    proptest! {
        #[test]
        fn every_float4_encodes_to_the_same_float4(number in any::<f32>()) {
            // Like the server, `f32` writes the shortest text that reads back as itself.
            let value = decode(&Type::FLOAT4, &number.to_string());
            let encoded = encode(&value).unwrap().unwrap();
            assert_eq!(encoded, number.to_string());
        }
    }
}
