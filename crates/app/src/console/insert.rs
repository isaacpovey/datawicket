use std::fmt::{self, Write};

use datawicket_core::{engine::Column, text::write_text, value::Value};

use crate::grid::{RowFormat, RowOf};

/// Stands where the table's name belongs, because a query does not say where its rows go.
const TABLE: &str = "table_name";

/// One statement for each row.
pub struct SqlInsert;

impl RowFormat for SqlInsert {
    fn name(&self) -> &'static str {
        "SQL insert"
    }

    fn extension(&self) -> &'static str {
        "sql"
    }

    /// One label with everything before the values, which is the same in every statement.
    fn labels(&self, columns: &[Column]) -> Vec<String> {
        let names = columns
            .iter()
            .map(|column| format!("\"{}\"", column.name.replace('"', "\"\"")));
        let names = names.collect::<Vec<_>>().join(", ");
        vec![format!("insert into {TABLE} ({names}) values (")]
    }

    fn start(&self, _: &[String]) -> String {
        String::new()
    }

    fn write_row(&self, out: &mut String, row: RowOf<'_>) {
        out.extend(row.labels.iter().map(String::as_str));
        for (position, value) in row.values.iter().enumerate() {
            out.push_str(if position == 0 { "" } else { ", " });
            write_literal(out, value);
        }
        out.push_str(");\n");
    }

    fn end(&self) -> &'static str {
        ""
    }
}

fn write_literal(out: &mut String, value: &Value) {
    let written = match value {
        Value::Null | Value::Bool(_) | Value::Int32(_) | Value::Int64(_) => write_text(out, value),
        Value::Decimal(text) if is_plain_number(text) => out.write_str(text),
        Value::Double(number) if number.is_finite() => write_text(out, value),
        Value::Array(items) => write_quoted(out, |quoted| write_array(quoted, items)),
        Value::Decimal(_)
        | Value::Double(_)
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
        | Value::Tagged { .. } => write_quoted(out, |quoted| write_text(quoted, value)),
    };
    // A `String` takes everything that is written to it.
    written.unwrap_or(());
}

/// The server sends these as text, and only digits are safe to write without quotes.
fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    digits.starts_with(|first: char| first.is_ascii_digit())
        && digits.ends_with(|last: char| last.is_ascii_digit())
        && digits.matches('.').count() <= 1
        && digits
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

/// Text with a backslash gets the `E` form, which means the same under every server setting.
fn write_quoted(
    out: &mut String,
    write: impl FnOnce(&mut Escaped<'_, String>) -> fmt::Result,
) -> fmt::Result {
    let start = out.len();
    out.push('\'');
    let mut quoted = Escaped {
        out,
        escape: |character| match character {
            '\'' => Some('\''),
            '\\' => Some('\\'),
            _ => None,
        },
    };
    write(&mut quoted)?;
    if out[start..].contains('\\') {
        out.insert(start, 'E');
    }
    out.write_char('\'')
}

/// As Postgres writes arrays inside a text literal.
fn write_array(out: &mut Escaped<'_, String>, items: &[Value]) -> fmt::Result {
    out.write_char('{')?;
    for (position, item) in items.iter().enumerate() {
        out.write_str(if position == 0 { "" } else { "," })?;
        match item {
            Value::Null => out.write_str("NULL")?,
            Value::Array(inner) => write_array(out, inner)?,
            Value::Bool(_)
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
            | Value::Document(_)
            | Value::Tagged { .. } => write_item(out, item)?,
        }
    }
    out.write_char('}')
}

fn write_item(out: &mut Escaped<'_, String>, item: &Value) -> fmt::Result {
    out.write_char('"')?;
    let mut inside = Escaped {
        out,
        escape: |character| matches!(character, '"' | '\\').then_some('\\'),
    };
    write_text(&mut inside, item)?;
    out.write_char('"')
}

/// Puts another character before each one that needs it.
struct Escaped<'a, W> {
    out: &'a mut W,
    escape: fn(char) -> Option<char>,
}

impl<W: Write> Write for Escaped<'_, W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            if let Some(before) = (self.escape)(character) {
                self.out.write_char(before)?;
            }
            self.out.write_char(character)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    fn column(name: &str) -> Column {
        Column {
            name: name.to_owned(),
            type_name: "text".to_owned(),
        }
    }

    #[test]
    fn a_value_cannot_end_its_own_quotes() {
        let decimal = |text: &str| Value::Decimal(text.to_owned());
        for (value, expected) in [
            (Value::Null, "null"),
            (text("null"), "'null'"),
            (text(""), "''"),
            (text("O'Brien"), "'O''Brien'"),
            (
                text("'); drop table orders; --"),
                "'''); drop table orders; --'",
            ),
            (text("\\'); --"), "E'\\\\''); --'"),
            (text("two\nlines"), "'two\nlines'"),
            (Value::Bool(true), "true"),
            (Value::Int64(-5), "-5"),
            (decimal("-12.50"), "-12.50"),
            (decimal("NaN"), "'NaN'"),
            (
                decimal("1); drop table orders; --1"),
                "'1); drop table orders; --1'",
            ),
            (decimal("1.2.3"), "'1.2.3'"),
            (Value::Double(f64::INFINITY), "'Infinity'"),
            (Value::Double(1e300), "1e300"),
            (Value::Bytes(vec![0, 39]), "E'\\\\x0027'"),
            (
                Value::Json("{\"a\": \"it's\"}".to_owned()),
                "'{\"a\": \"it''s\"}'",
            ),
            (
                Value::Array(vec![
                    Value::Int32(1),
                    Value::Null,
                    text("NULL"),
                    text("a\"b'c"),
                    Value::Array(vec![]),
                ]),
                "E'{\"1\",NULL,\"NULL\",\"a\\\\\"b''c\",{}}'",
            ),
            (
                Value::Tagged {
                    type_name: "interval".to_owned(),
                    text: "1 day".to_owned(),
                },
                "'1 day'",
            ),
        ] {
            let mut out = String::new();
            write_literal(&mut out, &value);
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn a_column_name_cannot_end_its_own_quotes() {
        let columns = [column("id"), column("a\") values (1); --")];
        let labels = SqlInsert.labels(&columns);
        let mut out = String::new();
        SqlInsert.write_row(
            &mut out,
            RowOf {
                labels: &labels,
                values: &[Value::Int32(1), Value::Null],
                position: 0,
            },
        );
        assert_eq!(
            out,
            "insert into table_name (\"id\", \"a\"\") values (1); --\") values (1, null);\n"
        );
    }
}
