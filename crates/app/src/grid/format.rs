use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use datawicket_core::{
    engine::Column,
    text::{write_json, write_quoted},
    value::Value,
};

use super::{selection::Block, text::full_text};

/// Shared, because a grid that gets more rows during a copy needs a list of its own.
pub type Row = Arc<[Value]>;

const NO_VALUE: &str = "missing";

/// For a field that a document does not have, which is not the same as one that is null.
pub fn no_value() -> Value {
    Value::Tagged {
        type_name: NO_VALUE.to_owned(),
        text: String::new(),
    }
}

pub fn is_no_value(value: &Value) -> bool {
    matches!(value, Value::Tagged { type_name, .. } if type_name == NO_VALUE)
}

/// A way to write rows as text. The same one serves the clipboard and files, and the owner of a
/// grid can add its own.
pub trait RowFormat: Send + Sync {
    fn name(&self) -> &'static str;

    /// Of a file in this format, without the dot.
    fn extension(&self) -> &'static str;

    /// What to write for the names of the columns. Worked out once and handed to the other calls.
    fn labels(&self, columns: &[Column]) -> Vec<String>;

    fn start(&self, labels: &[String]) -> String;

    fn write_row(&self, out: &mut String, row: RowOf<'_>);

    fn end(&self) -> &'static str;
}

pub type Formats = &'static [&'static dyn RowFormat];

#[derive(Debug, Clone, Copy)]
pub struct RowOf<'a> {
    pub labels: &'a [String],
    pub values: &'a [Value],
    /// Counted from zero.
    pub position: usize,
}

#[derive(Debug, Clone)]
/// Shares the rows with the grid, so that making it takes no time however many are selected.
pub struct Cells {
    pub columns: Arc<Vec<Column>>,
    pub rows: Arc<Vec<Row>>,
    pub block: Block,
}

impl Cells {
    pub fn text(&self, format: &dyn RowFormat) -> String {
        let columns = self.columns.get(self.block.columns.clone());
        let labels = format.labels(columns.unwrap_or(&[]));
        let mut text = format.start(&labels);
        for (position, row) in self.rows().iter().enumerate() {
            let row = RowOf {
                labels: &labels,
                values: self.values(row),
                position,
            };
            format.write_row(&mut text, row);
        }
        text.push_str(format.end());
        text
    }

    /// Tab-separated, which is what spreadsheets take. A single cell is copied as it is.
    pub fn plain_text(&self) -> String {
        if let [row] = self.rows()
            && let [value] = self.values(row)
        {
            return full_text(value);
        }
        self.text(&TabSeparated)
    }

    fn rows(&self) -> &[Row] {
        self.rows.get(self.block.rows.clone()).unwrap_or(&[])
    }

    /// A row the server cut short has no values past its end.
    fn values<'a>(&self, row: &'a Row) -> &'a [Value] {
        row.get(self.block.columns.clone()).unwrap_or(&[])
    }
}

/// Has no line with the column names, so that it can be pasted into the middle of a sheet.
pub struct TabSeparated;

impl RowFormat for TabSeparated {
    fn name(&self) -> &'static str {
        "Tab-separated"
    }

    fn extension(&self) -> &'static str {
        "tsv"
    }

    fn labels(&self, _: &[Column]) -> Vec<String> {
        vec![]
    }

    fn start(&self, _: &[String]) -> String {
        String::new()
    }

    fn write_row(&self, out: &mut String, row: RowOf<'_>) {
        write_fields(
            out,
            row.values,
            Separators {
                between: '\t',
                need_quotes: &['\t', '"', '\n', '\r'],
            },
        );
    }

    fn end(&self) -> &'static str {
        ""
    }
}

pub struct Csv;

const CSV_NEEDS_QUOTES: &[char] = &[',', '"', '\n', '\r'];

impl RowFormat for Csv {
    fn name(&self) -> &'static str {
        "CSV"
    }

    fn extension(&self) -> &'static str {
        "csv"
    }

    fn labels(&self, columns: &[Column]) -> Vec<String> {
        columns
            .iter()
            .map(|column| quoted_field(&column.name, CSV_NEEDS_QUOTES))
            .collect()
    }

    fn start(&self, labels: &[String]) -> String {
        let mut names = labels.join(",");
        names.push('\n');
        names
    }

    fn write_row(&self, out: &mut String, row: RowOf<'_>) {
        write_fields(
            out,
            row.values,
            Separators {
                between: ',',
                need_quotes: CSV_NEEDS_QUOTES,
            },
        );
    }

    fn end(&self) -> &'static str {
        ""
    }
}

#[derive(Clone, Copy)]
struct Separators {
    between: char,
    need_quotes: &'static [char],
}

/// Nothing at all for null, so that it differs from an empty text, as Postgres writes CSV.
fn write_fields(out: &mut String, values: &[Value], separators: Separators) {
    for (position, value) in values.iter().enumerate() {
        if position > 0 {
            out.push(separators.between);
        }
        if *value != Value::Null && !is_no_value(value) {
            out.push_str(&quoted_field(&full_text(value), separators.need_quotes));
        }
    }
    out.push('\n');
}

fn quoted_field(text: &str, need_quotes: &[char]) -> String {
    let has_outer_space = text.trim().len() != text.len();
    if text.is_empty() || has_outer_space || text.contains(need_quotes) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

pub struct Json;

impl RowFormat for Json {
    fn name(&self) -> &'static str {
        "JSON"
    }

    fn extension(&self) -> &'static str {
        "json"
    }

    fn labels(&self, columns: &[Column]) -> Vec<String> {
        let mut keys = Keys::default();
        columns
            .iter()
            .map(|column| {
                let mut label = String::new();
                // A `String` takes everything that is written to it.
                write_quoted(&mut label, &keys.unused(&column.name)).unwrap_or(());
                label
            })
            .collect()
    }

    fn start(&self, _: &[String]) -> String {
        "[".to_owned()
    }

    fn write_row(&self, out: &mut String, row: RowOf<'_>) {
        out.push_str(if row.position == 0 { "\n  {" } else { ",\n  {" });
        for (position, (label, value)) in row.labels.iter().zip(row.values).enumerate() {
            out.push_str(if position == 0 { "" } else { ", " });
            out.push_str(label);
            out.push_str(": ");
            // A `String` takes everything that is written to it.
            write_json(out, value).unwrap_or(());
        }
        out.push('}');
    }

    fn end(&self) -> &'static str {
        "\n]\n"
    }
}

/// Two columns can share a name, but most readers of an object keep one value for each key.
#[derive(Default)]
struct Keys<'a> {
    used: HashSet<String>,
    /// Goes on counting where it stopped, because all the columns can have one name.
    copies: HashMap<&'a str, usize>,
}

impl<'a> Keys<'a> {
    fn unused(&mut self, name: &'a str) -> String {
        let copy = self.copies.entry(name).or_insert(1);
        let mut key = name.to_owned();
        while !self.used.insert(key.clone()) {
            *copy += 1;
            key = format!("{name}_{copy}");
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> Column {
        Column {
            name: name.to_owned(),
            type_name: "text".to_owned(),
        }
    }

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    /// Columns `id` and `note`.
    fn cells(rows: &[[Value; 2]]) -> Cells {
        Cells {
            columns: vec![column("id"), column("note")].into(),
            rows: Arc::new(rows.iter().map(|row| Row::from(row.clone())).collect()),
            block: Block {
                rows: 0..rows.len(),
                columns: 0..2,
            },
        }
    }

    #[test]
    fn csv_quotes_only_what_would_read_back_differently() {
        for (value, expected) in [
            (Value::Null, ""),
            (text(""), r#""""#),
            (text("null"), "null"),
            (text("a,b"), r#""a,b""#),
            (text(r#"say "hi""#), r#""say ""hi""""#),
            (text("two\nlines"), "\"two\nlines\""),
            (text("two\r\nlines"), "\"two\r\nlines\""),
            (text(" padded"), r#"" padded""#),
            (text("a\tb"), "a\tb"),
            (text("=1+1"), "=1+1"),
            (text("-1"), "-1"),
            (Value::Json(r#"{"a":1}"#.to_owned()), r#""{""a"":1}""#),
        ] {
            let csv = cells(&[[Value::Int32(1), value]]).text(&Csv);
            assert_eq!(csv, format!("id,note\n1,{expected}\n"));
        }
    }

    #[test]
    fn csv_quotes_column_names_too() {
        let cells = Cells {
            columns: vec![column("a,b"), column("")].into(),
            ..cells(&[])
        };
        assert_eq!(cells.text(&Csv), "\"a,b\",\"\"\n");
    }

    #[test]
    fn a_range_is_copied_with_tabs_and_quotes_what_would_move_other_cells() {
        let range = cells(&[
            [Value::Int32(1), text("a\tb")],
            [Value::Null, text("two\nlines")],
            [Value::Int32(3), text("a,b")],
        ]);
        assert_eq!(
            range.plain_text(),
            "1\t\"a\tb\"\n\t\"two\nlines\"\n3\ta,b\n"
        );
    }

    #[test]
    fn one_cell_is_copied_as_it_is() {
        for (value, expected) in [
            (text("two\n\"lines\"\t"), "two\n\"lines\"\t"),
            (text(""), ""),
            (Value::Null, "null"),
        ] {
            let one = Cells {
                block: Block {
                    rows: 0..1,
                    columns: 1..2,
                },
                ..cells(&[[Value::Int32(1), value]])
            };
            assert_eq!(one.plain_text(), expected);
        }
    }

    #[test]
    fn only_the_selected_columns_are_copied() {
        let second = Cells {
            block: Block {
                rows: 0..2,
                columns: 1..2,
            },
            ..cells(&[[Value::Int32(1), text("a")], [Value::Int32(2), text("b")]])
        };
        assert_eq!(second.text(&Csv), "note\na\nb\n");
        assert_eq!(second.plain_text(), "a\nb\n");
    }

    #[test]
    fn json_is_a_list_of_objects_with_a_key_for_every_column() {
        assert_eq!(cells(&[]).text(&Json), "[\n]\n");
        let twice = Cells {
            columns: vec![column("id"), column("id")].into(),
            ..cells(&[
                [Value::Int32(1), Value::Null],
                [Value::Int32(2), text("\"")],
            ])
        };
        assert_eq!(
            twice.text(&Json),
            "[\n  {\"id\": 1, \"id_2\": null},\n  {\"id\": 2, \"id_2\": \"\\\"\"}\n]\n"
        );
        let taken = ["id_2", "id", "id"].map(column);
        assert_eq!(Json.labels(&taken), [r#""id_2""#, r#""id""#, r#""id_3""#]);
    }
}
