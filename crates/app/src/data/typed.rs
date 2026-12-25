//! Turns what somebody types into a value of the type that the field has.

mod moment;

use datawicket_core::{text::write_quoted, value::Value};
use datawicket_mongo::{ValueError, field_name_text, from_shell_text, to_shell_text};
use datawicket_postgres::{NotJson, check_json};

use self::moment::{date, date_time, date_time_with_offset, time};
use super::changes::is_same;
use crate::grid::full_text;

/// A longer document or list has a line for each part.
const LONGEST_LINE: usize = 60;
const INDENT: &str = "  ";

/// What a field takes, and so which editor it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// One of these.
    Choice(Vec<String>),
    Truth,
    Int32,
    Int64,
    Double,
    Decimal,
    Text,
    Bytes,
    Uuid,
    Date,
    Time,
    Timestamp,
    TimestampTz,
    ObjectId,
    Json,
    /// Of values of one kind, however deep, written as JSON with quotes around all but whole
    /// numbers.
    List(Box<Kind>),
    /// Any value, as mongosh writes it.
    Shell,
    /// Text that only the server can check.
    Tagged(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TypedError {
    #[error("This is not {0}")]
    Not(&'static str),
    #[error(transparent)]
    NotJson(#[from] NotJson),
    /// Read as a number it would lose digits.
    #[error("Write this in quotes, such as \"1.10\"")]
    NeedsQuotes,
    #[error("This value cannot be changed here without losing something. Use a query instead.")]
    WouldChange,
    #[error("This cannot be read: {0}")]
    NotShell(String),
}

impl Kind {
    /// `None` when the value says nothing about it, because it is null.
    pub fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Null => return None,
            Value::Bool(_) => Self::Truth,
            Value::Int32(_) => Self::Int32,
            Value::Int64(_) => Self::Int64,
            Value::Double(_) => Self::Double,
            Value::Decimal(_) => Self::Decimal,
            Value::Text(_) => Self::Text,
            Value::Bytes(_) => Self::Bytes,
            Value::Uuid(_) => Self::Uuid,
            Value::Date(_) => Self::Date,
            Value::Time(_) => Self::Time,
            Value::Timestamp(_) => Self::Timestamp,
            Value::TimestampTz(_) => Self::TimestampTz,
            Value::Json(_) => Self::Json,
            Value::ObjectId(_) => Self::ObjectId,
            Value::Array(items) => Self::List(Box::new(Self::of_items(items))),
            Value::Document(_) => Self::Shell,
            Value::Tagged { type_name, .. } => Self::Tagged(type_name.clone()),
        })
    }

    fn of_items(items: &[Value]) -> Self {
        let of = items.iter().find_map(|item| {
            let Value::Array(items) = item else {
                return Self::of(item);
            };
            Some(Self::of_items(items))
        });
        of.unwrap_or(Self::Text)
    }

    /// Unlike a column, a list in a document can hold values of any kind.
    pub fn in_document(value: &Value) -> Self {
        let kind = Self::of(value).filter(|kind| !matches!(kind, Self::List(_)));
        kind.unwrap_or(Self::Shell)
    }

    /// `None` when there are more than a list can hold.
    pub fn choices(&self) -> Option<Vec<String>> {
        match self {
            Self::Choice(labels) => Some(labels.clone()),
            Self::Truth => Some(vec!["true".to_owned(), "false".to_owned()]),
            Self::Int32
            | Self::Int64
            | Self::Double
            | Self::Decimal
            | Self::Text
            | Self::Bytes
            | Self::Uuid
            | Self::Date
            | Self::Time
            | Self::Timestamp
            | Self::TimestampTz
            | Self::ObjectId
            | Self::Json
            | Self::List(_)
            | Self::Shell
            | Self::Tagged(_) => None,
        }
    }

    /// `None` when its text is a single line.
    pub fn grammar(&self) -> Option<&'static str> {
        match self {
            Self::Shell => Some("javascript"),
            Self::Json | Self::List(_) => Some("json"),
            Self::Choice(_)
            | Self::Truth
            | Self::Int32
            | Self::Int64
            | Self::Double
            | Self::Decimal
            | Self::Text
            | Self::Bytes
            | Self::Uuid
            | Self::Date
            | Self::Time
            | Self::Timestamp
            | Self::TimestampTz
            | Self::ObjectId
            | Self::Tagged(_) => None,
        }
    }

    /// What an editor starts with. Reading it gives the same value again.
    pub fn text(&self, value: &Value) -> Result<String, TypedError> {
        let text = self.written(value)?;
        let has_parts = matches!(self, Self::List(_) | Self::Shell) && *value != Value::Null;
        match has_parts && !self.read(&text).is_ok_and(|read| is_same(&read, value)) {
            true => Err(TypedError::WouldChange),
            false => Ok(text),
        }
    }

    fn written(&self, value: &Value) -> Result<String, TypedError> {
        match (self, value) {
            (Self::Shell, value) => {
                shell_text((value, 0)).map_err(|error| TypedError::NotShell(error.to_string()))
            }
            (_, Value::Null) => Ok(String::new()),
            (Self::List(_), Value::Array(items)) => Ok(list_text(items)),
            (_, value) => Ok(full_text(value)),
        }
    }

    pub fn read(&self, typed: &str) -> Result<Value, TypedError> {
        let word = typed.trim();
        let number = "a whole number that fits here";
        match self {
            Self::Choice(labels) => match labels.iter().any(|label| label == typed) {
                true => Ok(Value::Text(typed.to_owned())),
                false => Err(TypedError::Not("one of the choices")),
            },
            Self::Truth => parsed(word.parse().map(Value::Bool), "true or false"),
            Self::Int32 => parsed(word.parse().map(Value::Int32), number),
            Self::Int64 => parsed(word.parse().map(Value::Int64), number),
            Self::Double => parsed(word.parse().map(Value::Double), "a number"),
            Self::Decimal if is_decimal(word) => Ok(Value::Decimal(word.to_owned())),
            Self::Decimal => Err(TypedError::Not("a number")),
            Self::Text => Ok(Value::Text(typed.to_owned())),
            Self::Uuid => parsed(word.parse().map(Value::Uuid), "a UUID"),
            Self::Bytes => written(bytes(word).map(Value::Bytes), BYTES),
            Self::Date => written(date(word).map(Value::Date), DATE),
            Self::Time => written(time(word).map(Value::Time), TIME),
            Self::Timestamp => written(date_time(word).map(Value::Timestamp), TIMESTAMP),
            Self::TimestampTz => {
                let value = date_time_with_offset(word).map(Value::TimestampTz);
                written(value, TIMESTAMP_TZ)
            }
            Self::ObjectId => written(object_id(word).map(Value::ObjectId), OBJECT_ID),
            Self::Json => {
                check_json(typed)?;
                Ok(Value::Json(word.to_owned()))
            }
            Self::List(of) => {
                check_json(typed)?;
                list(of, shell_value(typed)?)
            }
            Self::Shell => shell_value(typed),
            Self::Tagged(type_name) => Ok(Value::Tagged {
                type_name: type_name.clone(),
                text: typed.to_owned(),
            }),
        }
    }
}

const BYTES: &str = "bytes, which are written as \\x and two characters for each";
const DATE: &str = "a date, such as 2026-12-23";
const TIME: &str = "a time, such as 09:30:00";
const TIMESTAMP: &str = "a date and time, such as 2026-12-23 09:30:00";
const TIMESTAMP_TZ: &str = "a date and time with an offset, such as 2026-12-23 09:30:00+00";
const OBJECT_ID: &str = "an id of 24 characters";

fn written(value: Option<Value>, wanted: &'static str) -> Result<Value, TypedError> {
    value.ok_or(TypedError::Not(wanted))
}

fn parsed<E>(value: Result<Value, E>, wanted: &'static str) -> Result<Value, TypedError> {
    value.or(Err(TypedError::Not(wanted)))
}

/// Digits stay as they were typed, so that `1.10` does not become `1.1`.
fn is_decimal(text: &str) -> bool {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let has_digits = unsigned.starts_with(|first: char| first.is_ascii_digit() || first == '.');
    let is_word = matches!(unsigned, "NaN" | "Infinity");
    is_word || (has_digits && unsigned.parse::<f64>().is_ok())
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix("\\x")?.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits.chunks(2).map(byte).collect()
}

fn byte(digits: &[u8]) -> Option<u8> {
    let digit = |at: usize| char::from(*digits.get(at)?).to_digit(16);
    u8::try_from(digit(0)? * 16 + digit(1)?).ok()
}

fn object_id(text: &str) -> Option<[u8; 12]> {
    bytes(&format!("\\x{text}"))?.try_into().ok()
}

fn shell_text((value, depth): (&Value, usize)) -> Result<String, ValueError> {
    let text = to_shell_text(value)?;
    if text.len() <= LONGEST_LINE {
        return Ok(text);
    }
    let (marks, parts) = if let Value::Document(fields) = value {
        let fields = fields.iter().map(|(name, value)| {
            let value = shell_text((value, depth + 1))?;
            Ok(format!("{}: {value}", field_name_text(name)))
        });
        (("{", "}"), fields.collect::<Result<Vec<_>, _>>()?)
    } else if let Value::Array(items) = value {
        let items = items.iter().map(|item| shell_text((item, depth + 1)));
        (("[", "]"), items.collect::<Result<Vec<_>, _>>()?)
    } else {
        return Ok(text);
    };
    let outer = INDENT.repeat(depth);
    let between = format!(",\n{outer}{INDENT}");
    Ok(format!(
        "{}\n{outer}{INDENT}{}\n{outer}{}",
        marks.0,
        parts.join(&between),
        marks.1
    ))
}

fn shell_value(typed: &str) -> Result<Value, TypedError> {
    from_shell_text(typed).map_err(|error| TypedError::NotShell(error.to_string()))
}

fn list(of: &Kind, list: Value) -> Result<Value, TypedError> {
    let Value::Array(items) = list else {
        return Err(TypedError::Not("a list, which is written as [1, 2]"));
    };
    let items = items.into_iter().map(|item| match item {
        Value::Null => Ok(item),
        Value::Array(_) => self::list(of, item),
        Value::Double(_) if *of == Kind::Double => Ok(item),
        Value::Bool(_) | Value::Int32(_) | Value::Int64(_) | Value::Text(_) => {
            of.read(&full_text(&item))
        }
        Value::Double(_)
        | Value::Decimal(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Document(_)
        | Value::Tagged { .. } => Err(TypedError::NeedsQuotes),
    });
    items.collect::<Result<_, _>>().map(Value::Array)
}

fn list_text(items: &[Value]) -> String {
    let items = items.iter().map(|item| match item {
        Value::Null => "null".to_owned(),
        Value::Array(items) => list_text(items),
        Value::Bool(_) | Value::Int32(_) | Value::Int64(_) => full_text(item),
        Value::Double(_)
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
        | Value::Document(_)
        | Value::Tagged { .. } => quoted(item),
    });
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

fn quoted(item: &Value) -> String {
    let mut out = String::new();
    // Writing to a string cannot fail.
    write_quoted(&mut out, &full_text(item)).unwrap_or(());
    out
}

#[cfg(test)]
mod tests {
    use ::time::macros::{date, datetime, time};

    use super::*;

    #[test]
    fn a_value_is_the_same_after_its_text_is_read_again() {
        let text = |text: &str| Value::Text(text.to_owned());
        for value in [
            Value::Bool(true),
            Value::Int32(-5),
            Value::Int64(i64::MIN),
            Value::Double(1e300),
            Value::Double(f64::NEG_INFINITY),
            Value::Decimal("1204.00".to_owned()),
            Value::Decimal("NaN".to_owned()),
            text(" two\nlines "),
            Value::Bytes(vec![0, 255]),
            Value::Uuid("01020304-0506-0708-090a-0b0c0d0e0f10".parse().unwrap()),
            Value::Date(date!(2026 - 12 - 23)),
            Value::Time(time!(09:05:00.120)),
            Value::Timestamp(datetime!(2026-12-23 08:22:17.000001)),
            Value::TimestampTz(datetime!(2026-12-23 08:22:17 -03:30)),
            Value::ObjectId([10; 12]),
            Value::Json(r#"{"a": 1.10}"#.to_owned()),
            Value::Array(vec![
                Value::Decimal("1.10".to_owned()),
                Value::Null,
                Value::Array(vec![Value::Decimal("2".to_owned())]),
            ]),
            Value::Array(vec![
                Value::Array(vec![Value::Int32(1), Value::Null]),
                Value::Array(vec![Value::Int32(2), Value::Int32(3)]),
            ]),
            Value::Array(vec![Value::Json(r#"{"a": [1.10]}"#.to_owned())]),
            Value::Array(vec![Value::Double(0.5), Value::Double(f64::NAN)]),
            Value::Array(vec![text("a \"b\""), text("null")]),
            Value::Document(vec![("_id".to_owned(), Value::ObjectId([1; 12]))]),
            Value::Tagged {
                type_name: "point".to_owned(),
                text: "(1,2)".to_owned(),
            },
        ] {
            let kind = Kind::of(&value).unwrap();
            let read = kind.read(&kind.text(&value).unwrap()).unwrap();
            assert!(is_same(&read, &value), "{value:?} {read:?}");
        }
    }

    #[test]
    fn a_list_that_would_come_back_different_is_not_opened() {
        let infinity = Value::Tagged {
            type_name: "timestamp".to_owned(),
            text: "infinity".to_owned(),
        };
        let moment = Value::Timestamp(datetime!(2026-12-23 08:22:17));
        for items in [
            vec![infinity.clone(), moment.clone()],
            vec![moment, infinity],
            vec![Value::Text("a".to_owned()), Value::Int32(7)],
        ] {
            let value = Value::Array(items);
            let text = Kind::of(&value).unwrap().text(&value);
            assert_eq!(text, Err(TypedError::WouldChange));
        }
    }

    #[test]
    fn a_list_in_a_document_keeps_the_type_of_each_item() {
        let items = vec![
            Value::Text("a".to_owned()),
            Value::Int32(7),
            Value::Int64(7),
            Value::Double(7.0),
            Value::Bool(true),
            Value::Document(vec![]),
        ];
        let value = Value::Array(items);
        let kind = Kind::in_document(&value);
        assert_eq!(kind.read(&kind.text(&value).unwrap()), Ok(value));
    }

    #[test]
    fn a_long_document_has_a_line_for_each_part() {
        let named = |name: &str, value| (name.to_owned(), value);
        let item = Value::Document(vec![
            named("sku", Value::Text("KT-3059-BLK".to_owned())),
            named("a.b", Value::Int32(2)),
        ]);
        let cart = Value::Document(vec![
            named("_id", Value::ObjectId([1; 12])),
            named("items", Value::Array(vec![item.clone(), item])),
            named("note", Value::Null),
        ]);
        let text = Kind::Shell.text(&cart).unwrap();
        assert_eq!(text.lines().count(), 8);
        assert!(text.lines().all(|line| line.len() <= LONGEST_LINE));
        assert_eq!(Kind::Shell.read(&text), Ok(cart));
    }

    #[test]
    fn what_does_not_fit_the_type_is_refused() {
        for (kind, typed) in [
            (Kind::Int32, "2147483648"),
            (Kind::Int64, "1.5"),
            (Kind::Int64, ""),
            (Kind::Double, "one"),
            (Kind::Decimal, "1,204.00"),
            (Kind::Decimal, "inf"),
            (Kind::Truth, "yes"),
            (Kind::Bytes, "\\x0"),
            (Kind::Bytes, "\\xéé"),
            (Kind::Date, "2026-02-30"),
            (Kind::Date, "23/12/2026"),
            (Kind::Time, "25:00"),
            (Kind::TimestampTz, "2026-12-23 08:00"),
            (Kind::ObjectId, "0a0a"),
            (Kind::Json, "{a: 1}"),
            (Kind::Json, "1 2"),
            (Kind::List(Box::new(Kind::Int32)), "[1, \"x\"]"),
            (Kind::List(Box::new(Kind::Int32)), "{}"),
            (Kind::List(Box::new(Kind::Decimal)), "[1.10]"),
            (Kind::List(Box::new(Kind::Json)), "[{\"a\": 1.10}]"),
            (Kind::List(Box::new(Kind::Text)), "[{\"a\": 1}]"),
            (Kind::Choice(vec!["paid".to_owned()]), "sold"),
            (Kind::Shell, "db.carts.drop()"),
        ] {
            assert!(kind.read(typed).is_err(), "{kind:?} {typed}");
        }
    }
}
