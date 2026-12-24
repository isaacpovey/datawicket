use std::ops::RangeInclusive;

use datawicket_core::value::Value;
use serde_json::json;
use time::format_description::well_known::Rfc3339;

use super::{quoted, to_bson};

const YEARS_WITH_FOUR_DIGITS: RangeInclusive<i32> = 1970..=9999;

/// The value as relaxed extended JSON, which `mongoimport` and `EJSON.parse` read. Written field
/// by field, because a map would change their order and drop the ones that repeat. What MongoDB
/// cannot hold, such as a function from a script, is written as text.
pub fn to_extended_json(value: &Value) -> String {
    let mut json = String::new();
    write_extended_json(&mut json, value);
    json
}

fn write_extended_json(out: &mut String, value: &Value) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                out.push_str(if position == 0 { "" } else { ", " });
                write_extended_json(out, item);
            }
            out.push(']');
        }
        Value::Document(fields) => {
            out.push('{');
            for (position, (name, field)) in fields.iter().enumerate() {
                out.push_str(if position == 0 { "" } else { ", " });
                out.push_str(&quoted(name).to_string());
                out.push_str(": ");
                write_extended_json(out, field);
            }
            out.push('}');
        }
        Value::Double(number) if !number.is_finite() => {
            out.push_str(&json!({ "$numberDouble": not_finite(*number) }).to_string());
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. } => {
            let json = scalar(value).unwrap_or_else(|| quoted(&other_text(value)).to_string());
            out.push_str(&json);
        }
    }
}

fn scalar(value: &Value) -> Option<String> {
    if let Some(date) = date_text(value) {
        return Some(json!({ "$date": date }).to_string());
    }
    serde_json::to_string(&to_bson(value).ok()?).ok()
}

/// The driver writes every date as a number.
fn date_text(value: &Value) -> Option<String> {
    let Value::TimestampTz(date) = value else {
        return None;
    };
    let has_text = YEARS_WITH_FOUR_DIGITS.contains(&date.year());
    has_text.then(|| date.format(&Rfc3339).ok())?
}

fn other_text(value: &Value) -> String {
    match value {
        Value::Tagged { text, .. } | Value::Decimal(text) | Value::Json(text) => text.clone(),
        Value::Date(date) => date.to_string(),
        Value::Time(time) => time.to_string(),
        Value::Timestamp(at) => at.to_string(),
        Value::TimestampTz(at) => at.to_string(),
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::ObjectId(_)
        | Value::Array(_)
        | Value::Document(_) => String::new(),
    }
}

fn not_finite(number: f64) -> &'static str {
    match number {
        f64::INFINITY => "Infinity",
        f64::NEG_INFINITY => "-Infinity",
        _ => "NaN",
    }
}
