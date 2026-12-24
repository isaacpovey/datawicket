//! Values as text and as JSON, for everything that copies, shows or sends them.

use std::{
    borrow::Cow,
    fmt::{self, Write},
};

use crate::value::Value;

/// Numbers and embedded JSON keep their own text, so nothing is rounded or reordered.
pub fn write_json(out: &mut impl Write, value: &Value) -> fmt::Result {
    match value {
        Value::Null | Value::Bool(_) | Value::Int32(_) | Value::Int64(_) | Value::Json(_) => {
            write_text(out, value)
        }
        Value::Double(number) if number.is_finite() => write_text(out, value),
        Value::Decimal(text) if is_json_number(text) => out.write_str(text),
        Value::Text(text) | Value::Decimal(text) | Value::Tagged { text, .. } => {
            write_quoted(out, text)
        }
        Value::Bytes(_) => {
            // The text starts with a \, which JSON writes twice.
            out.write_str("\"\\")?;
            write_text(out, value)?;
            out.write_char('"')
        }
        Value::Double(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_) => {
            out.write_char('"')?;
            write_text(out, value)?;
            out.write_char('"')
        }
        Value::Array(items) => {
            out.write_char('[')?;
            for (position, item) in items.iter().enumerate() {
                out.write_str(if position == 0 { "" } else { ", " })?;
                write_json(out, item)?;
            }
            out.write_char(']')
        }
        Value::Document(fields) => {
            out.write_char('{')?;
            for (position, (name, field)) in fields.iter().enumerate() {
                out.write_str(if position == 0 { "" } else { ", " })?;
                write_quoted(out, name)?;
                out.write_str(": ")?;
                write_json(out, field)?;
            }
            out.write_char('}')
        }
    }
}

pub fn write_quoted(out: &mut impl Write, text: &str) -> fmt::Result {
    out.write_char('"')?;
    for character in text.chars() {
        match character {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", u32::from(character))?,
            _ => out.write_char(character)?,
        }
    }
    out.write_char('"')
}

/// Writes the characters that change where or how the text after them is shown as `\u001b`, as
/// JSON does. Line breaks and tabs stay.
pub fn escape_controls(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_control) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match is_control(character) {
            true => escaped.push_str(&format!("\\u{:04x}", u32::from(character))),
            false => escaped.push(character),
        }
    }
    Cow::Owned(escaped)
}

fn is_control(character: char) -> bool {
    match character {
        '\n' | '\t' => false,
        // Line ends, and marks that turn the direction of the text.
        '\u{2028}' | '\u{2029}' | '\u{61c}' | '\u{200e}' | '\u{200f}' => true,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => true,
        _ => character.is_control(),
    }
}

fn is_json_number(text: &str) -> bool {
    let is_digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (digits, None),
    };
    is_digits(whole) && (whole == "0" || !whole.starts_with('0')) && fraction.is_none_or(is_digits)
}

pub fn write_text(out: &mut impl Write, value: &Value) -> fmt::Result {
    match value {
        Value::Null => out.write_str("null"),
        Value::Bool(truth) => write!(out, "{truth}"),
        Value::Int32(number) => write!(out, "{number}"),
        Value::Int64(number) => write!(out, "{number}"),
        Value::Double(number) => write_double(out, *number),
        Value::Decimal(text) | Value::Text(text) | Value::Json(text) => out.write_str(text),
        Value::Bytes(bytes) => {
            out.write_str("\\x")?;
            write_hex(out, bytes)
        }
        Value::Uuid(id) => write!(out, "{id}"),
        Value::Date(date) => write_date(out, *date),
        Value::Time(time) => write_time(out, *time),
        Value::Timestamp(at) => write_date_time(out, (at.date(), at.time())),
        Value::TimestampTz(at) => {
            write_date_time(out, (at.date(), at.time()))?;
            write_offset(out, at.offset().as_hms())
        }
        Value::ObjectId(bytes) => write_hex(out, bytes),
        Value::Array(_) | Value::Document(_) => write_json(out, value),
        Value::Tagged { text, .. } => out.write_str(text),
    }
}

fn write_hex(out: &mut impl Write, bytes: &[u8]) -> fmt::Result {
    bytes.iter().try_for_each(|byte| write!(out, "{byte:02x}"))
}

/// Reads back as the same number. Without an exponent `1e300` would be 301 digits.
fn write_double(out: &mut impl Write, number: f64) -> fmt::Result {
    let size = number.abs();
    if number.is_nan() {
        out.write_str("NaN")
    } else if number.is_infinite() {
        out.write_str(if number > 0. { "Infinity" } else { "-Infinity" })
    } else if size != 0. && !(1e-5..1e16).contains(&size) {
        write!(out, "{number:e}")
    } else {
        write!(out, "{number}")
    }
}

fn write_date(out: &mut impl Write, date: time::Date) -> fmt::Result {
    let (year, month, day) = date.to_calendar_date();
    write!(out, "{year:04}-{:02}-{day:02}", u8::from(month))
}

fn write_time(out: &mut impl Write, time: time::Time) -> fmt::Result {
    let (hour, minute, second, nanosecond) = time.as_hms_nano();
    write!(out, "{hour:02}:{minute:02}:{second:02}")?;
    if nanosecond == 0 {
        return Ok(());
    }
    let fraction = format!("{nanosecond:09}");
    write!(out, ".{}", fraction.trim_end_matches('0'))
}

fn write_date_time(out: &mut impl Write, (date, time): (time::Date, time::Time)) -> fmt::Result {
    write_date(out, date)?;
    out.write_char(' ')?;
    write_time(out, time)
}

fn write_offset(out: &mut impl Write, (hours, minutes, seconds): (i8, i8, i8)) -> fmt::Result {
    let is_behind = hours < 0 || minutes < 0 || seconds < 0;
    out.write_char(if is_behind { '-' } else { '+' })?;
    write!(out, "{:02}", hours.unsigned_abs())?;
    if minutes != 0 || seconds != 0 {
        write!(out, ":{:02}", minutes.unsigned_abs())?;
    }
    if seconds != 0 {
        write!(out, ":{:02}", seconds.unsigned_abs())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use time::macros::{date, datetime, time};

    use super::*;

    fn text(value: &Value) -> String {
        let mut text = String::new();
        write_text(&mut text, value).unwrap();
        text
    }

    #[test]
    fn a_value_is_written_exactly() {
        for (value, expected) in [
            (Value::Null, "null"),
            (Value::Bool(true), "true"),
            (Value::Int64(i64::MIN), "-9223372036854775808"),
            (Value::Double(0.1), "0.1"),
            (Value::Double(0.), "0"),
            (Value::Double(1e300), "1e300"),
            (Value::Double(1.5e-7), "1.5e-7"),
            (Value::Double(f64::NEG_INFINITY), "-Infinity"),
            (Value::Double(f64::NAN), "NaN"),
            (Value::Decimal("12.50".to_owned()), "12.50"),
            (Value::Text("null".to_owned()), "null"),
            (Value::Bytes(vec![0, 255]), "\\x00ff"),
            (Value::ObjectId([10; 12]), "0a0a0a0a0a0a0a0a0a0a0a0a"),
            (Value::Date(date!(2026 - 01 - 02)), "2026-01-02"),
            (Value::Time(time!(09:05:00)), "09:05:00"),
            (Value::Time(time!(09:05:00.120)), "09:05:00.12"),
            (
                Value::Timestamp(datetime!(2026-01-02 09:05:07.000001)),
                "2026-01-02 09:05:07.000001",
            ),
            (
                Value::TimestampTz(datetime!(2026-01-02 09:05 +10)),
                "2026-01-02 09:05:00+10",
            ),
            (
                Value::TimestampTz(datetime!(2026-01-02 09:05 -03:30)),
                "2026-01-02 09:05:00-03:30",
            ),
            (
                Value::Array(vec![Value::Text("a,b".to_owned()), Value::Null]),
                r#"["a,b", null]"#,
            ),
        ] {
            assert_eq!(text(&value), expected);
        }
    }

    fn json(value: &Value) -> String {
        let mut text = String::new();
        write_json(&mut text, value).unwrap();
        text
    }

    #[test]
    fn every_value_is_valid_json_that_keeps_its_digits() {
        let decimal = |text: &str| Value::Decimal(text.to_owned());
        for (value, expected) in [
            (Value::Null, "null"),
            (Value::Int64(9_007_199_254_740_993), "9007199254740993"),
            (Value::Double(1e300), "1e300"),
            (Value::Double(f64::NAN), r#""NaN""#),
            (decimal("0.10"), "0.10"),
            (
                decimal("-12345678901234567890.5"),
                "-12345678901234567890.5",
            ),
            (decimal("NaN"), r#""NaN""#),
            (decimal("007"), r#""007""#),
            (decimal("1."), r#""1.""#),
            (Value::Text("null".to_owned()), r#""null""#),
            (
                Value::Text("a\"b\\c\n\u{1}é".to_owned()),
                "\"a\\\"b\\\\c\\n\\u0001é\"",
            ),
            (Value::Bytes(vec![1]), r#""\\x01""#),
            (
                Value::Json(r#"{"b":1, "a":1.0}"#.to_owned()),
                r#"{"b":1, "a":1.0}"#,
            ),
            (
                Value::Document(vec![
                    ("z".to_owned(), Value::Int32(1)),
                    ("a".to_owned(), Value::Array(vec![])),
                ]),
                r#"{"z": 1, "a": []}"#,
            ),
        ] {
            assert_eq!(json(&value), expected);
        }
    }
}
