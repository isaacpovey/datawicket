use std::fmt::{self, Write};

use datawicket_core::value::Value;
use gpui::SharedString;

use super::{Nested, json::write_json};
use crate::tree::summary;

/// Laying out a line costs its whole length, so a long value is cut before that.
pub const LINE_CHARACTERS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    Start,
    /// Numbers, so that their digits line up.
    End,
}

pub fn alignment(value: &Value) -> Option<Alignment> {
    match value {
        Value::Null => None,
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_) => {
            Some(Alignment::End)
        }
        Value::Bool(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Array(_)
        | Value::Document(_)
        | Value::Tagged { .. } => Some(Alignment::Start),
    }
}

/// The exact value, however long.
pub fn full_text(value: &Value) -> String {
    let mut text = String::new();
    // A `String` takes everything that is written to it.
    write_text(&mut text, value).unwrap_or(());
    text
}

/// One line that shows as much of the value as a cell can hold.
pub fn cell_text(value: &Value) -> SharedString {
    let mut line = Cut::at(LINE_CHARACTERS);
    // It only fails when the line is full.
    write_text(&mut line, value).unwrap_or(());
    line.on_one_line()
}

pub fn nested_text(value: &Value, nested: Nested) -> SharedString {
    match (nested, summary(value)) {
        (Nested::Summarised, Some(summary)) => summary.into(),
        (Nested::Summarised, None) | (Nested::Written, _) => cell_text(value),
    }
}

/// As much of a text as a line can hold.
pub fn one_line(text: &str) -> SharedString {
    let mut line = Cut::at(LINE_CHARACTERS);
    // It only fails when the line is full.
    line.write_str(text).unwrap_or(());
    line.on_one_line()
}

pub fn visible(text: &str) -> SharedString {
    text.chars().map(on_one_line).collect::<String>().into()
}

/// Marks what would break the line, and characters that could make the text read as another.
fn on_one_line(character: char) -> char {
    match character {
        '\n' => '↵',
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
        control if control.is_control() => ' ',
        visible => visible,
    }
}

/// Fails once it holds this many characters, which stops whoever is writing.
pub struct Cut {
    pub text: String,
    pub is_cut: bool,
    left: usize,
}

impl Cut {
    pub fn at(characters: usize) -> Self {
        Self {
            text: String::new(),
            is_cut: false,
            left: characters,
        }
    }

    fn on_one_line(mut self) -> SharedString {
        if self.is_cut {
            self.text.push('…');
        }
        visible(&self.text)
    }
}

impl Write for Cut {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            let Some(left) = self.left.checked_sub(1) else {
                self.is_cut = true;
                return Err(fmt::Error);
            };
            self.left = left;
            self.text.push(character);
        }
        Ok(())
    }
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
            assert_eq!(full_text(&value), expected);
        }
    }

    #[test]
    fn a_cell_shows_one_line_that_is_not_too_long() {
        let text = |text: &str| cell_text(&Value::Text(text.to_owned()));
        assert_eq!(text("two\r\nlines\tand a tab"), "two ↵lines and a tab");
        assert_eq!(text("safe\u{202e}exe.txt"), "safe\u{fffd}exe.txt");
        assert_eq!(text(&"é".repeat(300)), "é".repeat(300));
        assert_eq!(text(&"é".repeat(301)), format!("{}…", "é".repeat(300)));
    }
}
