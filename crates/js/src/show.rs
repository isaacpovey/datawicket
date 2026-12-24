use std::{borrow::Cow, fmt, iter};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use datawicket_core::value::Value;
use time::{OffsetDateTime, UtcOffset};

use crate::unfit::Unfit;

const LABEL_LIMIT_CHARS: usize = 40;

/// Writes a value the way it would be typed in a script.
pub(crate) struct Shown<'a>(pub &'a Value);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bare = || bare_text(self.0);
        match self.0 {
            Value::Text(text) => write!(f, "{text:?}"),
            Value::ObjectId(_) => write!(f, "ObjectId(\"{}\")", bare()),
            Value::Int64(_) => write!(f, "NumberLong(\"{}\")", bare()),
            Value::Decimal(text) => write!(f, "NumberDecimal({text:?})"),
            Value::Uuid(_) => write!(f, "UUID(\"{}\")", bare()),
            Value::Bytes(_) => write!(f, "BinData(0, \"{}\")", bare()),
            Value::TimestampTz(_) => write!(f, "ISODate(\"{}\")", bare()),
            Value::Tagged { type_name, text } if type_name != text => {
                write!(f, "{type_name}({text})")
            }
            Value::Null
            | Value::Bool(_)
            | Value::Int32(_)
            | Value::Double(_)
            | Value::Date(_)
            | Value::Time(_)
            | Value::Timestamp(_)
            | Value::Json(_)
            | Value::Tagged { .. } => f.write_str(&bare()),
            Value::Array(items) => {
                f.write_str("[")?;
                write_list(f, items.iter().map(Shown))?;
                f.write_str("]")
            }
            Value::Document(fields) if fields.is_empty() => f.write_str("{}"),
            Value::Document(fields) => {
                f.write_str("{ ")?;
                write_list(f, fields.iter().map(ShownField))?;
                f.write_str(" }")
            }
        }
    }
}

struct ShownField<'a>(&'a (String, Value));

impl fmt::Display for ShownField<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (key, value) = self.0;
        if is_identifier(key) {
            write!(f, "{key}: {}", Shown(value))
        } else {
            write!(f, "{key:?}: {}", Shown(value))
        }
    }
}

pub(crate) fn is_identifier(key: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    key.starts_with(|c: char| is_part(c) && !c.is_ascii_digit()) && key.chars().all(is_part)
}

fn write_list(
    f: &mut fmt::Formatter<'_>,
    parts: impl Iterator<Item = impl fmt::Display>,
) -> fmt::Result {
    for (index, part) in parts.enumerate() {
        let separator = if index == 0 { "" } else { ", " };
        write!(f, "{separator}{part}")?;
    }
    Ok(())
}

/// The value alone, without the name of its type.
pub(crate) fn bare_text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::Null => "null".into(),
        Value::Bool(flag) => flag.to_string().into(),
        Value::Int32(number) => number.to_string().into(),
        Value::Int64(number) => number.to_string().into(),
        Value::Double(number) => double_text(*number).into(),
        Value::Decimal(text) | Value::Text(text) | Value::Json(text) => text.into(),
        Value::Tagged { text, .. } => text.into(),
        Value::Bytes(bytes) => BASE64.encode(bytes).into(),
        Value::Uuid(uuid) => uuid.to_string().into(),
        Value::Date(date) => date.to_string().into(),
        Value::Time(time) => time.to_string().into(),
        Value::Timestamp(timestamp) => timestamp.to_string().into(),
        Value::TimestampTz(timestamp) => utc_text(*timestamp).into(),
        Value::ObjectId(bytes) => bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        Value::Array(_) | Value::Document(_) => Shown(value).to_string().into(),
    }
}

fn double_text(number: f64) -> String {
    match number.abs() {
        f64::INFINITY => format!("{}Infinity", if number > 0.0 { "" } else { "-" }),
        size if size != 0.0 && !(1e-6..1e21).contains(&size) => format!("{number:e}"),
        _ => number.to_string(),
    }
}

fn utc_text(timestamp: OffsetDateTime) -> String {
    // Only fails in the last hours of the year 9999
    let utc = timestamp
        .checked_to_offset(UtcOffset::UTC)
        .unwrap_or(timestamp);
    let fraction = match utc.nanosecond() {
        0 => String::new(),
        nanoseconds => {
            let digits = format!("{nanoseconds:09}");
            format!(".{}", digits.trim_end_matches('0'))
        }
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
        utc.year(),
        u8::from(utc.month()),
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second(),
    )
}

/// One line of source. Characters that cannot be seen are written as escapes, so that a
/// label cannot hide part of what ran.
pub(crate) fn label(text: &str) -> String {
    let visible: String = text
        .split_whitespace()
        .flat_map(|word| iter::once(' ').chain(word.chars()))
        .skip(1)
        .flat_map(|c| {
            let backslashes = usize::from(matches!(c, '"' | '\'' | '\\'));
            c.escape_debug().skip(backslashes)
        })
        // One more than fits shows that something was left out
        .take(LABEL_LIMIT_CHARS + 1)
        .collect();
    shorten(&visible, LABEL_LIMIT_CHARS)
}

/// Cuts text to `limit` characters, ending in `…` when anything was left out.
pub(crate) fn shorten(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text.to_owned(),
        Some(_) => text
            .chars()
            .take(limit.saturating_sub(1))
            .chain(['…'])
            .collect(),
    }
}

/// Refuses to grow past its limit, since escapes can make text many times longer.
pub(crate) struct BoundedText {
    pub text: String,
    pub limit: usize,
}

impl fmt::Write for BoundedText {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        if self.text.len() + part.len() > self.limit {
            return Err(fmt::Error);
        }
        self.text.push_str(part);
        Ok(())
    }
}

/// Shows a host's value with the depth limit of the script's own values.
pub(crate) fn cut_below(value: Value, levels: usize) -> Value {
    match value {
        Value::Array(_) | Value::Document(_) if levels == 0 => Unfit::TooDeep.into_shown(),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| cut_below(item, levels - 1))
                .collect(),
        ),
        Value::Document(fields) => Value::Document(
            fields
                .into_iter()
                .map(|(key, field)| (key, cut_below(field, levels - 1)))
                .collect(),
        ),
        value @ (Value::Null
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
        | Value::Tagged { .. }) => value,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::label;
    use crate::limits::SOURCE_LIMIT_BYTES;

    /// A script can ask for one label after the other.
    #[test]
    fn a_label_takes_no_longer_when_its_source_is_long() {
        let source = "a ".repeat(SOURCE_LIMIT_BYTES / 2);
        let started = Instant::now();
        for _ in 0..100 {
            label(&source);
        }
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
