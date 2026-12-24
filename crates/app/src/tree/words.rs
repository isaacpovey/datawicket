use datawicket_core::value::Value;
use datawicket_mongo::{ValueError, to_extended_json, to_shell_text};
use datawicket_ui::Tokens;
use gpui::{Hsla, SharedString};

use super::outline::{
    Fold, Inside, Line, LineKind, NodePath, Notation, child_count, inside, value_at,
};
use crate::{
    console::count,
    grid::{cell_text, one_line, visible},
};

/// Turning a value into text costs its whole length, so a long one is cut before that.
const TEXT_CHARACTERS: usize = 300;
const SHORT_ID_CHARACTERS: usize = 12;

/// What one line of a tree says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineText {
    pub name: Option<SharedString>,
    pub value: SharedString,
    pub paint: Paint,
    /// Said in a faint colour after the value.
    pub note: Option<SharedString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// Braces and what is said about them.
    Punctuation,
    Null,
    Keyword,
    Number,
    Text,
    /// What the shell writes as a call, such as `ObjectId("…")`.
    Call,
}

impl Paint {
    pub fn color(self, tokens: &Tokens) -> Hsla {
        match self {
            Self::Punctuation => tokens.muted,
            Self::Null => tokens.dim,
            Self::Keyword => tokens.code_keyword,
            Self::Number => tokens.code_number,
            Self::Text => tokens.code_string,
            Self::Call => tokens.code_function,
        }
    }
}

pub fn line_text((root, notation): (&Value, Notation), line: &Line) -> Option<LineText> {
    let value = value_at(root, &line.path)?;
    let comma = comma_after((root, notation), &line.path);
    let punctuation = |text: String| LineText {
        name: None,
        value: format!("{text}{comma}").into(),
        paint: Paint::Punctuation,
        note: None,
    };
    let LineKind::Value(fold) = line.kind else {
        return Some(punctuation(braces(value).1.to_owned()));
    };
    let line_text = match (fold, notation, summary(value)) {
        (Fold::Open, Notation::Json, _) => LineText {
            value: braces(value).0.into(),
            ..punctuation(String::new())
        },
        (_, _, Some(summary)) => punctuation(summary),
        (_, _, None) => LineText {
            value: format!("{}{comma}", scalar_text(value, notation)).into(),
            paint: paint(value),
            ..punctuation(String::new())
        },
    };
    Some(LineText {
        name: name_of((root, notation), &line.path),
        note: match (notation, fold) {
            (Notation::Tree, Fold::Closed) => short_id(value).map(Into::into),
            (Notation::Tree, Fold::None) => type_beside(value).map(Into::into),
            (Notation::Tree, Fold::Open) | (Notation::Json, _) => None,
        },
        ..line_text
    })
}

/// What stands for something that is not written out, such as `{ 2 fields }`.
pub fn summary(value: &Value) -> Option<String> {
    let about = |number: usize, thing| count(u64::try_from(number).unwrap_or(u64::MAX), thing);
    match inside(value) {
        Inside::Nothing => None,
        Inside::Items([]) => Some("[]".to_owned()),
        Inside::Fields([]) => Some("{}".to_owned()),
        Inside::Items(items) => Some(format!("[ {} ]", about(items.len(), "item"))),
        Inside::Fields(fields) => Some(format!("{{ {} }}", about(fields.len(), "field"))),
    }
}

/// The type, where the value alone does not tell it.
pub fn type_beside(value: &Value) -> Option<&'static str> {
    match value {
        Value::Int64(_) => Some("long"),
        Value::Double(_) => Some("double"),
        Value::Decimal(_) => Some("decimal"),
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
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
        | Value::Tagged { .. } => None,
    }
}

fn paint(value: &Value) -> Paint {
    match value {
        Value::Null => Paint::Null,
        Value::Bool(_) => Paint::Keyword,
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_) => Paint::Number,
        Value::Text(_) | Value::Json(_) => Paint::Text,
        Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. } => Paint::Call,
        Value::Array(_) | Value::Document(_) => Paint::Punctuation,
    }
}

fn braces(value: &Value) -> (&'static str, &'static str) {
    match inside(value) {
        Inside::Items(_) => ("[", "]"),
        Inside::Nothing | Inside::Fields(_) => ("{", "}"),
    }
}

fn comma_after((root, notation): (&Value, Notation), path: &NodePath) -> &'static str {
    let around = path.parent().and_then(|parent| value_at(root, &parent));
    let siblings = around.map_or(0, child_count);
    let is_last = path
        .0
        .last()
        .is_none_or(|position| position + 1 >= siblings);
    match notation {
        Notation::Json if !is_last => ",",
        Notation::Json | Notation::Tree => "",
    }
}

fn name_of((root, notation): (&Value, Notation), path: &NodePath) -> Option<SharedString> {
    let position = *path.0.last()?;
    let around = value_at(root, &path.parent()?)?;
    match (inside(around), notation) {
        (Inside::Nothing, _) | (Inside::Items(_), Notation::Json) => None,
        (Inside::Items(_), Notation::Tree) => Some(position.to_string().into()),
        (Inside::Fields(fields), Notation::Tree) => Some(one_line(&fields.get(position)?.0)),
        (Inside::Fields(fields), Notation::Json) => {
            let name = Value::Text(fields.get(position)?.0.clone());
            Some(scalar_text(&name, Notation::Json))
        }
    }
}

/// Starts and ends like the whole id, which is enough to tell a few documents apart.
fn short_id(value: &Value) -> Option<String> {
    let Inside::Fields(fields) = inside(value) else {
        return None;
    };
    let (_, id) = fields.iter().find(|(name, _)| name == "_id")?;
    let id: Vec<char> = summary(id)
        .unwrap_or_else(|| cell_text(id).into())
        .chars()
        .collect();
    let start: String = id.iter().take(4).collect();
    Some(match id.len() {
        0..=SHORT_ID_CHARACTERS => id.into_iter().collect(),
        length => start + "…" + &id[length - 4..].iter().collect::<String>(),
    })
}

fn scalar_text(value: &Value, notation: Notation) -> SharedString {
    let written = |value: &Value| match notation {
        Notation::Tree => to_shell_text(value),
        Notation::Json => Ok(to_extended_json(value)),
    };
    let text = match (value, notation) {
        (Value::Int64(_) | Value::Double(_) | Value::Decimal(_), Notation::Tree) => {
            return cell_text(value);
        }
        (Value::Text(text), _) => written(&Value::Text(cut(text))),
        (Value::Bytes(bytes), _) if bytes.len() > TEXT_CHARACTERS => {
            written(&Value::Bytes(bytes[..TEXT_CHARACTERS].to_vec())).map(|text| text + "…")
        }
        (Value::Tagged { text, .. }, _) if text.len() > TEXT_CHARACTERS => {
            return cell_text(value);
        }
        _ => written(value),
    };
    // Nothing in MongoDB, such as a function that a script left behind.
    text.map_or_else(|_: ValueError| cell_text(value), |text| visible(&text))
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(TEXT_CHARACTERS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::{super::outline::Outline, *};

    fn document(fields: Vec<(&str, Value)>) -> Value {
        let fields = fields.into_iter();
        Value::Document(
            fields
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    fn written(value: &Value, outline: &Outline) -> Vec<String> {
        let lines = outline.lines(value, 0..outline.line_count(value));
        lines
            .iter()
            .map(|line| {
                let said = line_text((value, outline.notation()), line).unwrap();
                let name = said
                    .name
                    .map(|name| format!("{name}: "))
                    .unwrap_or_default();
                let note = said
                    .note
                    .map(|note| format!(" ~{note}"))
                    .unwrap_or_default();
                format!("{name}{}{note}", said.value)
            })
            .collect()
    }

    #[test]
    fn a_tree_says_what_mongosh_would_and_the_types_that_are_not_clear() {
        let value = Value::Array(vec![
            document(vec![
                ("_id", Value::ObjectId([0x64; 12])),
                ("status", text("open")),
                ("total", Value::Double(20.0)),
                ("seats", Value::Int32(3)),
                ("views", Value::Int64(3)),
                ("rate", Value::Decimal("0.10".to_owned())),
                ("items", Value::Array(vec![Value::Null])),
                ("tags", Value::Array(vec![])),
                ("shipping", document(vec![("country", text("DE"))])),
                (
                    "updatedAt",
                    Value::TimestampTz(datetime!(2026-11-28 09:14:03 UTC)),
                ),
                (
                    "handler",
                    Value::Tagged {
                        type_name: "function".to_owned(),
                        text: "function".to_owned(),
                    },
                ),
            ]),
            document(vec![("_id", Value::ObjectId([0xab; 12]))]),
            document(vec![("_id", text("DE"))]),
        ]);
        assert_eq!(
            written(&value, &Outline::at_first((&value, 1))),
            [
                "0: { 11 fields }",
                r#"_id: ObjectId("646464646464646464646464")"#,
                r#"status: "open""#,
                "total: 20 ~double",
                "seats: 3",
                "views: 3 ~long",
                "rate: 0.10 ~decimal",
                "items: [ 1 item ]",
                "tags: []",
                "shipping: { 1 field }",
                r#"updatedAt: ISODate("2026-11-28T09:14:03Z")"#,
                "handler: function",
                "1: { 1 field } ~abab…abab",
                "2: { 1 field } ~DE",
            ]
        );
    }

    #[test]
    fn json_lines_are_json_when_everything_is_open() {
        let cart = document(vec![
            ("_id", Value::ObjectId([0x64; 12])),
            ("total", Value::Double(20.0)),
            ("items", Value::Array(vec![text("a"), text("b")])),
            ("notes", document(vec![])),
        ]);
        let value = Value::Array(vec![cart, Value::Null]);
        let mut outline = Outline::everything((&value, Notation::Json));
        assert_eq!(
            written(&value, &outline),
            [
                "[",
                "{",
                r#""_id": {"$oid":"646464646464646464646464"},"#,
                r#""total": 20.0,"#,
                r#""items": ["#,
                r#""a","#,
                r#""b""#,
                "],",
                r#""notes": {}"#,
                "},",
                "null",
                "]",
            ]
        );
        outline.close(&NodePath(vec![0]));
        assert_eq!(
            written(&value, &outline),
            ["[", "{ 4 fields },", "null", "]"]
        );
    }

    #[test]
    fn a_line_never_holds_more_than_it_can_show() {
        let long = "é\n".repeat(100_000);
        for value in [
            text(&long),
            Value::Bytes(vec![7; 1_000_000]),
            Value::Tagged {
                type_name: "code".to_owned(),
                text: long.clone(),
            },
            document(vec![(long.as_str(), text(&long))]),
        ] {
            let lines = [Notation::Tree, Notation::Json]
                .map(|notation| written(&value, &Outline::everything((&value, notation))));
            for line in lines.iter().flatten() {
                assert!(line.chars().count() < 1_500);
                assert!(!line.contains('\n'));
            }
        }
    }
}
