use std::ops::Range;

use datawicket_core::{
    browse::{Condition, Test},
    catalog::{Field, Index, IndexKey, MixedTypes, ObjectDetail, ObjectRef, PathKind, TypeShare},
    value::Value,
};
use datawicket_mongo::field_name_text;
use gpui::SharedString;

use super::words::{line, percent, share_of_documents};
use crate::{grid::cell_text, tree::is_understood_in_path};

const NUMBER: &str = "number";
const EXAMPLES_CHARACTERS: usize = 300;

/// A field that was found in a sample, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaField {
    pub path: Vec<String>,
    pub name: SharedString,
    pub full_name: SharedString,
    pub types: SharedString,
    /// What several types mean for a query, when it would miss documents.
    pub warning: Option<Warning>,
    pub presence: f64,
    pub examples: SharedString,
    pub smallest: Option<SharedString>,
    pub largest: Option<SharedString>,
    pub coverage: Coverage,
    pub points_to: Option<ObjectRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub title: SharedString,
    pub message: SharedString,
    /// Where the message has code in it.
    pub condition: Range<usize>,
    /// The documents that a search for the usual type misses. `None` when no query can name the
    /// field.
    pub missed: Option<Condition>,
}

/// How far an index helps to find documents by one field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    First,
    /// Only for a query with everything that one of these names.
    With(Vec<Way>),
    No,
    NotKnown,
}

/// What a query needs besides this field to use an index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Way {
    pub fields: Vec<String>,
    /// It has to search for words.
    pub for_words: bool,
    /// It needs the condition that the index was made with.
    pub partial: bool,
}

impl SchemaField {
    pub fn depth(&self) -> usize {
        self.path.len().saturating_sub(1)
    }
}

pub fn schema_fields(detail: &ObjectDetail) -> Vec<SchemaField> {
    let fields = detail.fields.iter();
    fields.map(|field| schema_field(field, detail)).collect()
}

fn schema_field(field: &Field, detail: &ObjectDetail) -> SchemaField {
    let in_query = name_in_query(&field.path);
    let mut relations = detail.relations.iter();
    let relation = in_query.as_ref().and_then(|name| {
        relations.find(|it| it.from == detail.object && it.from_fields == [name.as_str()])
    });
    let range = field.range.as_ref();
    SchemaField {
        name: field.path.last().map_or_else(SharedString::default, line),
        types: types(&field.types).into(),
        warning: field.mixed.as_ref().map(|mixed| {
            let name = match field.path_kind {
                PathKind::OneField => in_query.as_deref(),
                PathKind::MergedNames => None,
            };
            Warning {
                missed: name.map(|_| of_types(&mixed.others, &field.path)),
                ..warning(mixed, (field, name.and_then(shell_name)))
            }
        }),
        presence: field.presence,
        examples: examples(field).into(),
        smallest: range.map(|range| cell_text(&range.smallest)),
        largest: range.map(|range| cell_text(&range.largest)),
        coverage: match (&in_query, &detail.indexes) {
            (None, _) => Coverage::No,
            (Some(_), None) => Coverage::NotKnown,
            (Some(name), Some(indexes)) => coverage(indexes, name),
        },
        points_to: relation.map(|it| it.to.clone()),
        path: field.path.clone(),
        full_name: line(field.path.join(".")),
    }
}

/// `None` when a query or an index with this name would be about another field.
fn name_in_query(path: &[String]) -> Option<String> {
    let is_understood = |name: &String| is_understood_in_path(name);
    path.iter().all(is_understood).then(|| path.join("."))
}

fn types(types: &[TypeShare]) -> String {
    match types {
        [only] => only.name.clone(),
        several => several
            .iter()
            .map(|it| format!("{} {}", it.name, percent(it.share)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A text has quotes when some of the others are no texts.
fn examples(field: &Field) -> String {
    let several_types = field.types.len() > 1;
    let shown = |value: &Value| {
        let text = cell_text(value);
        match several_types && matches!(value, Value::Text(_)) {
            true => format!("\"{text}\""),
            false => text.to_string(),
        }
    };
    let all: Vec<_> = field.examples.iter().map(shown).collect();
    all.join(", ").chars().take(EXAMPLES_CHARACTERS).collect()
}

fn warning(mixed: &MixedTypes, (field, name): (&Field, Option<SharedString>)) -> Warning {
    let title = match mixed.others.len() {
        1 => "Two types found".to_owned(),
        2 => "Three types found".to_owned(),
        others => format!("{} types found", others + 1),
    };
    let stored_as = match mixed.others.as_slice() {
        [only] => with_article(only),
        _ => "another type".to_owned(),
    };
    let number = field.examples.iter().find(|value| is_number(value));
    let before = format!(
        "{} store this as {stored_as}, so ",
        share_of_documents(mixed.missed)
    );
    let (condition, code) = match (mixed.usual.as_str(), number, name) {
        (NUMBER, Some(number), Some(name)) => {
            let condition = format!("{{ {name}: {{ $gt: {} }} }}", cell_text(number));
            let code = before.len()..before.len() + condition.len();
            (condition, code)
        }
        (usual, _, _) => (format!("a search for {}", with_article(usual)), 0..0),
    };
    Warning {
        title: title.into(),
        message: format!("{before}{condition} skips them.").into(),
        condition: code,
        missed: None,
    }
}

fn of_types(types: &[String], path: &[String]) -> Condition {
    let types = types.iter().flat_map(|name| match name.as_str() {
        // It stands for both.
        "string" => vec!["string".to_owned(), "symbol".to_owned()],
        _ => vec![name.clone()],
    });
    Condition {
        path: path.to_vec(),
        test: Test::HasType(types.collect()),
    }
}

fn with_article(name: &str) -> String {
    match name.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => format!("an {name}"),
        false => format!("a {name}"),
    }
}

/// `None` when it cannot be shown as it is, because it is too long for one line.
fn shell_name(name: &str) -> Option<SharedString> {
    let text = field_name_text(name);
    let shown = line(&text);
    (shown == text).then_some(shown)
}

fn is_number(value: &Value) -> bool {
    match value {
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_) => true,
        Value::Null
        | Value::Bool(_)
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
        | Value::Tagged { .. } => false,
    }
}

/// What all indexes together have to offer.
fn coverage(indexes: &[Index], field: &str) -> Coverage {
    let usable = indexes.iter().filter(|it| it.usable);
    let mut ways: Vec<_> = usable.filter_map(|index| way(index, field)).collect();
    // One that does for another comes before it
    ways.sort_by_key(|way| (way.fields.len(), way.for_words, way.partial));
    let fewest = ways.into_iter().fold(Vec::<Way>::new(), |mut fewest, way| {
        if !fewest.iter().any(|known| known.does_for(&way)) {
            fewest.push(way);
        }
        fewest
    });
    match fewest.first() {
        None => Coverage::No,
        Some(way) if *way == Way::default() => Coverage::First,
        Some(_) => Coverage::With(fewest),
    }
}

/// `None` when no query can use the index for this field.
fn way(index: &Index, field: &str) -> Option<Way> {
    let for_words = index
        .keys
        .iter()
        .any(|key| matches!(key, IndexKey::Text(_)));
    let is_in = |outer: &String| {
        let rest = field.strip_prefix(outer.as_str());
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    let position = index.keys.iter().position(|key| match key {
        IndexKey::Field(name) => !for_words && name == field,
        IndexKey::Text(names) => names.is_empty() || names.iter().any(|name| name == field),
        IndexKey::Wildcard { only, except } => {
            (only.is_empty() || only.iter().any(is_in)) && !except.iter().any(is_in)
        }
        IndexKey::Expression => false,
    })?;
    let before = index.keys[..position].iter().map(|key| match key {
        IndexKey::Field(name) => Some(name.clone()),
        IndexKey::Expression | IndexKey::Text(_) | IndexKey::Wildcard { .. } => None,
    });
    Some(Way {
        fields: before.collect::<Option<_>>()?,
        for_words,
        partial: index.partial,
    })
}

impl Way {
    /// Whether whoever can use the other one can use this one too.
    fn does_for(&self, other: &Self) -> bool {
        self.fields.iter().all(|it| other.fields.contains(it))
            && self.for_words <= other.for_words
            && self.partial <= other.partial
    }

    fn words(&self) -> String {
        let filter = self.partial.then_some("the index's filter");
        let needed: Vec<_> = self
            .fields
            .iter()
            .map(String::as_str)
            .chain(filter)
            .collect();
        let needed = needed.join(" and ");
        match (self.for_words, needed.is_empty()) {
            (true, true) => "for a text search".to_owned(),
            (true, false) => format!("for a text search with {needed}"),
            (false, _) => format!("with {needed}"),
        }
    }
}

impl Coverage {
    pub fn words(&self) -> SharedString {
        match self {
            Self::First => "Yes".into(),
            Self::With(ways) => {
                let ways: Vec<_> = ways.iter().map(Way::words).collect();
                line(format!("Only {}", ways.join(", or ")))
            }
            Self::No => "No".into(),
            Self::NotKnown => "Not known".into(),
        }
    }
}
