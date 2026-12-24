use std::{
    collections::{HashMap, HashSet},
    iter, slice,
};

use datawicket_core::{engine::Column, value::Value};
use datawicket_mongo::to_extended_json;

use crate::grid::{Json, RowFormat, RowOf, is_no_value, no_value};

/// Of what is not a document, and so has no fields.
const VALUE_COLUMN: &str = "value";

/// The top-level fields of some documents, in the order they are first seen.
#[derive(Debug, Default)]
pub struct Fields {
    names: Vec<String>,
    places: HashMap<String, usize>,
    /// How many there are, also when not all of them have a column.
    pub count: usize,
}

/// A list is its items, and anything else is one of its own.
pub fn items(value: &Value) -> &[Value] {
    if let Value::Array(items) = value {
        items
    } else {
        slice::from_ref(value)
    }
}

impl Fields {
    /// Documents whose field names are ids can have as many fields as there are documents.
    pub fn of(items: &[Value], most: usize) -> Self {
        let mut fields = Self::default();
        let mut others = HashSet::new();
        for name in items.iter().flat_map(names) {
            if fields.places.contains_key(name) {
                continue;
            }
            if fields.names.len() < most {
                fields.places.insert(name.to_owned(), fields.names.len());
                fields.names.push(name.to_owned());
            } else {
                others.insert(name);
            }
        }
        fields.count = fields.names.len() + others.len();
        fields
    }

    pub fn columns(&self) -> Vec<Column> {
        let column = |name: &String| Column {
            name: name.clone(),
            type_name: String::new(),
        };
        self.names.iter().map(column).collect()
    }

    pub fn has_all_of(&self, item: &Value) -> bool {
        names(item).all(|name| self.places.contains_key(name))
    }

    pub fn row(&self, item: &Value) -> Vec<Value> {
        let mut row = vec![no_value(); self.names.len()];
        let mut put = |name: &str, value: &Value| {
            if let Some(place) = self.places.get(name) {
                row[*place] = value.clone();
            }
        };
        if let Value::Document(fields) = item {
            // Of a name that repeats, the first one counts.
            for (name, value) in fields.iter().rev() {
                put(name, value);
            }
        } else {
            put(VALUE_COLUMN, item);
        }
        row
    }
}

/// MongoDB allows it, but a row has one place for each name.
pub fn has_repeated_field(item: &Value) -> bool {
    let mut seen = HashSet::new();
    names(item).any(|name| !seen.insert(name))
}

fn names(item: &Value) -> Box<dyn Iterator<Item = &str> + '_> {
    if let Value::Document(fields) = item {
        Box::new(fields.iter().map(|(name, _)| name.as_str()))
    } else {
        Box::new(iter::once(VALUE_COLUMN))
    }
}

/// Without columns, a row is one whole document.
pub struct ExtendedJson;

impl RowFormat for ExtendedJson {
    fn name(&self) -> &'static str {
        Json.name()
    }

    fn extension(&self) -> &'static str {
        Json.extension()
    }

    fn labels(&self, columns: &[Column]) -> Vec<String> {
        Json.labels(columns)
    }

    fn start(&self, labels: &[String]) -> String {
        Json.start(labels)
    }

    fn write_row(&self, out: &mut String, row: RowOf<'_>) {
        out.push_str(if row.position == 0 { "\n  " } else { ",\n  " });
        if row.labels.is_empty() {
            return row
                .values
                .iter()
                .for_each(|value| out.push_str(&to_extended_json(value)));
        }
        let fields = row.labels.iter().zip(row.values);
        let fields = fields.filter(|(_, value)| !is_no_value(value));
        out.push('{');
        for (position, (label, value)) in fields.enumerate() {
            out.push_str(if position == 0 { "" } else { ", " });
            out.push_str(label);
            out.push_str(": ");
            out.push_str(&to_extended_json(value));
        }
        out.push('}');
    }

    fn end(&self) -> &'static str {
        Json.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Csv, TabSeparated};

    fn document(fields: &[(&str, Value)]) -> Value {
        let fields = fields.iter();
        Value::Document(
            fields
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn mixed() -> Vec<Value> {
        let nested = document(&[("country", Value::Text("DE".to_owned()))]);
        vec![
            document(&[("a", Value::Int32(1)), ("b", Value::Null)]),
            document(&[("c", nested), ("a", Value::Int64(2))]),
            Value::Bool(true),
        ]
    }

    fn written(format: &dyn RowFormat, columns: &[Column], rows: &[Vec<Value>]) -> String {
        let labels = format.labels(columns);
        let mut out = format.start(&labels);
        for (position, values) in rows.iter().enumerate() {
            let row = RowOf {
                labels: &labels,
                values,
                position,
            };
            format.write_row(&mut out, row);
        }
        out + format.end()
    }

    #[test]
    fn every_field_gets_a_column_in_the_order_it_is_first_seen() {
        let items = mixed();
        let fields = Fields::of(&items, 10);
        let columns = fields.columns();
        let rows: Vec<_> = items.iter().map(|item| fields.row(item)).collect();
        assert_eq!(fields.count, 4);
        assert_eq!(
            written(&Csv, &columns, &rows),
            "a,b,c,value\n1,,,\n2,,\"{\"\"country\"\": \"\"DE\"\"}\",\n,,,true\n"
        );
        assert_eq!(written(&TabSeparated, &columns, &rows[..1]), "1\t\t\t\n");
        assert_eq!(
            written(&ExtendedJson, &columns, &rows),
            concat!(
                "[\n  {\"a\": 1, \"b\": null},",
                "\n  {\"a\": 2, \"c\": {\"country\": \"DE\"}},",
                "\n  {\"value\": true}\n]\n"
            )
        );
    }

    #[test]
    fn whole_documents_keep_their_own_order() {
        let rows: Vec<_> = mixed().into_iter().map(|item| vec![item]).collect();
        assert_eq!(
            written(&ExtendedJson, &[], &rows[1..]),
            "[\n  {\"c\": {\"country\": \"DE\"}, \"a\": 2},\n  true\n]\n"
        );
    }

    #[test]
    fn fields_past_the_last_column_are_counted() {
        let items: Vec<_> = (0..100)
            .map(|id| document(&[(&format!("id{}", id % 50), Value::Null)]))
            .collect();
        let fields = Fields::of(&items, 20);
        assert_eq!((fields.columns().len(), fields.count), (20, 50));
        assert_eq!(fields.row(&items[30]), vec![no_value(); 20]);
    }

    #[test]
    fn a_name_that_repeats_shows_its_first_value() {
        let twice = document(&[("a", Value::Int32(1)), ("a", Value::Int32(2))]);
        let fields = Fields::of(slice::from_ref(&twice), 5);
        assert_eq!(fields.row(&twice), [Value::Int32(1)]);
    }

    #[test]
    fn one_value_is_a_list_of_one() {
        assert_eq!(items(&Value::Int32(5)), [Value::Int32(5)]);
        assert_eq!(items(&Value::Array(vec![])), []);
    }
}
