use std::collections::BTreeMap;

use datawicket_core::{
    catalog::TypeShare,
    engine::{Matched, Preview, PreviewColumn, PreviewRow},
    value::Value,
};
use mongodb::bson::{Bson, Document};

use super::{change::WrittenChange, shell_text};
use crate::{
    catalog::type_name,
    value::{sent_value, to_bson, to_shell_text},
};

const ID: &str = "_id";
/// The name of the column for a change that has none for each field.
const WHOLE_UPDATE: &str = "update";
/// Tells the text of an update from a value.
const EXPRESSION: &str = "expression";

/// A field that a change names, and what happens to it.
#[derive(Debug, PartialEq)]
pub(super) struct FieldUpdate {
    pub path: String,
    pub effect: Effect,
}

#[derive(Debug, PartialEq)]
pub(super) enum Effect {
    Set(Value),
    Unset,
    Add(Value),
    /// Only the server can say what comes of it.
    Other(String),
}

/// What a document has where a path leads.
#[derive(Clone, Copy)]
enum Place<'a> {
    Holds(&'a Value),
    /// The server makes the field, and every object on the way to it.
    Missing,
    /// It leads through a value that is not an object. The server refuses to put anything there.
    Blocked,
}

/// The documents as they are and as they would be, without the count.
pub(super) fn sample(change: &WrittenChange, documents: &[Value]) -> Preview {
    match &change.update {
        None => deleted(documents),
        Some(update) => updated(&field_updates(update), documents),
    }
}

fn deleted(documents: &[Value]) -> Preview {
    let mut names: Vec<&str> = vec![];
    for (name, _) in documents.iter().flat_map(fields) {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    let rows = documents.iter().map(|document| PreviewRow {
        before: names
            .iter()
            .map(|name| value_or_null(field(document, name)))
            .collect(),
        after: None,
    });
    preview(&names, rows.collect())
}

fn updated(updates: &[FieldUpdate], documents: &[Value]) -> Preview {
    let paths = updates.iter().map(|update| update.path.as_str());
    let names: Vec<_> = [ID].into_iter().chain(paths).collect();
    let rows = documents.iter().map(|document| {
        let id = value_or_null(field(document, ID));
        let old = updates.iter().map(|update| at(document, &update.path));
        let new = updates.iter().map(|update| update.on(document));
        PreviewRow {
            before: [id.clone()]
                .into_iter()
                .chain(old.map(Place::value))
                .collect(),
            after: Some([id].into_iter().chain(new).collect()),
        }
    });
    preview(&names, rows.collect())
}

fn preview(names: &[&str], sample: Vec<PreviewRow>) -> Preview {
    let columns = names.iter().enumerate().map(|(index, name)| PreviewColumn {
        name: (*name).to_owned(),
        types: types(sample.iter().filter_map(|row| row.before.get(index))),
    });
    Preview {
        matched: Matched::Unknown,
        columns: columns.collect(),
        sample,
    }
}

/// Every field once, however many operators name it. The server refuses such an update.
pub(super) fn field_updates(update: &Bson) -> Vec<FieldUpdate> {
    let Some(operators) = update.as_document() else {
        return vec![FieldUpdate {
            path: WHOLE_UPDATE.to_owned(),
            effect: Effect::Other(shell_text(update).unwrap_or_default()),
        }];
    };
    let updates = operators.iter().flat_map(|(operator, fields)| {
        let fields = fields.as_document().into_iter().flatten();
        fields.map(move |(path, operand)| FieldUpdate {
            path: path.clone(),
            effect: Effect::of(operator, (path, operand)),
        })
    });
    updates.collect()
}

impl FieldUpdate {
    fn on(&self, document: &Value) -> Value {
        let before = at(document, &self.path);
        let after = self.effect.on(before);
        let stays = match before {
            Place::Holds(before) => self.effect != Effect::Unset && *before == after,
            Place::Missing | Place::Blocked => self.effect == Effect::Unset,
        };
        // The server refuses to change an id
        match self.path.split('.').next() == Some(ID) && !stays {
            true => self.effect.shown(),
            false => after,
        }
    }
}

impl Effect {
    fn of(operator: &str, (path, operand): (&String, &Bson)) -> Self {
        let whole = || {
            let update = Document::from_iter([(path.clone(), operand.clone())]);
            let update = shell_text(&update.into()).unwrap_or_default();
            Self::Other(format!("{operator}: {update}"))
        };
        // `$` in a path stands for items that only the server can find
        if path.split('.').any(|name| name.starts_with('$')) {
            return whole();
        }
        match (operator, sent_value(operand)) {
            ("$set", Ok(new)) => Self::Set(new),
            ("$unset", _) => Self::Unset,
            ("$inc", Ok(by)) if is_number(&by) => Self::Add(by),
            _ => whole(),
        }
    }

    fn on(&self, before: Place<'_>) -> Value {
        match (self, before) {
            (Self::Set(_) | Self::Add(_), Place::Blocked) | (Self::Other(_), _) => self.shown(),
            (Self::Set(new), Place::Holds(_) | Place::Missing) => new.clone(),
            (Self::Unset, _) => Value::Null,
            (Self::Add(by), Place::Missing) => by.clone(),
            (Self::Add(by), Place::Holds(before)) => {
                sum(before, by).unwrap_or_else(|| self.shown())
            }
        }
    }

    /// The update itself, for what the server refuses or only the server can say.
    fn shown(&self) -> Value {
        let with = |operator: &str, operand: &Value| {
            let operand = to_shell_text(operand).unwrap_or_default();
            format!("{operator}: {operand}")
        };
        expression(match self {
            Self::Set(new) => with("$set", new),
            Self::Unset => "$unset: \"\"".to_owned(),
            Self::Add(by) => with("$inc", by),
            Self::Other(text) => text.clone(),
        })
    }
}

impl Place<'_> {
    fn value(self) -> Value {
        match self {
            Self::Holds(value) => value.clone(),
            Self::Missing | Self::Blocked => Value::Null,
        }
    }
}

fn is_number(value: &Value) -> bool {
    matches!(
        value,
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_)
    )
}

/// As the server adds. `None` where that is an error, or takes decimal arithmetic.
fn sum(before: &Value, by: &Value) -> Option<Value> {
    let whole = |value: &Value| {
        if let Value::Int64(number) = value {
            return Some(*number);
        }
        int(value).map(i64::from)
    };
    let double = |value: &Value| {
        if let Value::Double(number) = value {
            return Some(*number);
        }
        whole(value)?.to_string().parse().ok()
    };
    if let (Some(before), Some(by)) = (int(before), int(by))
        && let Some(sum) = before.checked_add(by)
    {
        return Some(Value::Int32(sum));
    }
    if let (Some(before), Some(by)) = (whole(before), whole(by)) {
        return before.checked_add(by).map(Value::Int64);
    }
    Some(Value::Double(double(before)? + double(by)?))
}

fn int(value: &Value) -> Option<i32> {
    let Value::Int32(number) = value else {
        return None;
    };
    Some(*number)
}

/// Follows a path such as `items.0.price`.
fn at<'a>(document: &'a Value, path: &str) -> Place<'a> {
    let mut at = Place::Holds(document);
    for name in path.split('.') {
        let Place::Holds(value) = at else {
            return at;
        };
        at = inside(value, name);
    }
    at
}

fn inside<'a>(value: &'a Value, name: &str) -> Place<'a> {
    if let Value::Document(_) = value {
        return field(value, name).map_or(Place::Missing, Place::Holds);
    }
    let (Value::Array(items), Some(index)) = (value, index(name)) else {
        return Place::Blocked;
    };
    items.get(index).map_or(Place::Missing, Place::Holds)
}

/// The server takes `01` as an index too, but not `+1`.
fn index(name: &str) -> Option<usize> {
    let is_index = name.bytes().all(|byte| byte.is_ascii_digit());
    is_index.then(|| name.parse().ok())?
}

fn field<'a>(document: &'a Value, name: &str) -> Option<&'a Value> {
    let mut fields = fields(document).iter();
    fields
        .find(|(known, _)| known == name)
        .map(|(_, value)| value)
}

fn fields(value: &Value) -> &[(String, Value)] {
    if let Value::Document(fields) = value {
        return fields;
    }
    &[]
}

fn value_or_null(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or(Value::Null)
}

fn types<'a>(values: impl Iterator<Item = &'a Value>) -> Vec<TypeShare> {
    let mut counts: BTreeMap<_, u32> = BTreeMap::new();
    for value in values.filter_map(|value| to_bson(value).ok()) {
        *counts.entry(type_name(value.element_type())).or_default() += 1;
    }
    let all: u32 = counts.values().sum();
    let mut shares: Vec<_> = counts.into_iter().collect();
    shares.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let shares = shares.into_iter().map(|(name, count)| TypeShare {
        name: name.to_owned(),
        share: f64::from(count) / f64::from(all),
    });
    shares.collect()
}

fn expression(text: String) -> Value {
    Value::Tagged {
        type_name: EXPRESSION.to_owned(),
        text,
    }
}
