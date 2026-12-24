use std::{
    fmt::{self, Write},
    str::Chars,
};

use datawicket_core::value::Value;

use super::text::{Cut, write_text};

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

fn is_json_number(text: &str) -> bool {
    let is_digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (digits, None),
    };
    is_digits(whole) && (whole == "0" || !whole.starts_with('0')) && fraction.is_none_or(is_digits)
}

/// Bytes read for each character shown. Only text that is nearly all space needs more.
const READ_FOR_EACH: usize = 20;

/// Spreads JSON over lines, up to this many characters. Works on the text, because reading it
/// into numbers and maps would round some values and drop repeated keys.
pub fn pretty(json: &str, characters: usize) -> Cut {
    let read = json.floor_char_boundary(characters * READ_FOR_EACH);
    let mut out = Cut::at(characters);
    // It only fails when it is full.
    write_pretty(&mut out, &json[..read]).unwrap_or(());
    out.is_cut |= read < json.len();
    out
}

fn write_pretty(out: &mut Cut, json: &str) -> fmt::Result {
    let mut depth: usize = 0;
    let mut rest = json.trim_start().chars();
    while let Some(character) = rest.next() {
        match character {
            '"' => {
                out.write_char('"')?;
                write_rest_of_string(out, &mut rest)?;
            }
            '{' | '[' => {
                out.write_char(character)?;
                let after = rest.as_str().trim_start();
                if after.starts_with(['}', ']']) {
                    out.write_str(&after[..1])?;
                    rest = after[1..].chars();
                } else {
                    depth += 1;
                    new_line(out, depth)?;
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                new_line(out, depth)?;
                out.write_char(character)?;
            }
            ',' => {
                out.write_char(',')?;
                new_line(out, depth)?;
            }
            ':' => out.write_str(": ")?,
            space if space.is_ascii_whitespace() => {}
            other => out.write_char(other)?,
        }
    }
    Ok(())
}

fn new_line(out: &mut Cut, depth: usize) -> fmt::Result {
    out.write_char('\n')?;
    (0..depth).try_for_each(|_| out.write_str("  "))
}

/// Up to and with its closing quote.
fn write_rest_of_string(out: &mut Cut, rest: &mut Chars<'_>) -> fmt::Result {
    let mut is_escaped = false;
    for character in rest {
        out.write_char(character)?;
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn pretty_json_changes_only_the_space_between_values() {
        for (text, expected) in [
            ("1.10", "1.10"),
            ("{ }", "{}"),
            (
                r#"{"b":[1,2.50],"a":{"k":"x, {y}: \"z\""},"a":[]}"#,
                "{\n  \"b\": [\n    1,\n    2.50\n  ],\n  \"a\": {\n    \"k\": \"x, {y}: \\\"z\\\"\"\n  },\n  \"a\": []\n}",
            ),
            (r#"{"open": "never closed"#, "{\n  \"open\": \"never closed"),
        ] {
            assert_eq!(pretty(text, 1000).text, expected);
        }
    }

    #[test]
    fn pretty_json_does_not_read_through_endless_space() {
        let space = " ".repeat(10_000);
        for json in [
            format!("{space}1"),
            format!("[{space}1]"),
            format!("[1{space}]"),
        ] {
            assert!(pretty(&json, 50).is_cut);
        }
    }

    #[test]
    fn pretty_json_stops_at_its_limit_however_deep_the_input_is() {
        assert_eq!(pretty(&"[".repeat(1_000_000), 50).text.chars().count(), 50);
    }
}
