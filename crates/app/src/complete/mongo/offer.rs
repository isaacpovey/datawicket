use std::sync::Arc;

use datawicket_core::value::Value;
use datawicket_mongo::{Method, ScriptObject, field_name_text, to_shell_text};

use super::{
    scan::is_identifier,
    shape::{Origin, Path},
    word::{Quoted, Word, end_of_path, is_path},
};
use crate::complete::{
    Insertion, Suggestion, SuggestionKind,
    matching::Typed,
    rank::{self, Ranked, Usage, matched},
};

/// What every object in JavaScript has, so that a collection with this name needs another way.
const MEMBERS_OF_ALL: &[&str] = &[
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "then",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// Something that may fit, before it is compared with what was typed.
#[derive(Debug)]
pub struct Offer {
    kind: SuggestionKind,
    label: String,
    name_start: usize,
    detail: String,
    writes: Writes,
}

#[derive(Debug)]
enum Writes {
    /// The name of a field in an object.
    Key(String),
    Text(String),
    /// Something that is not text, as it is typed.
    Code(String),
    /// Behind a dot, one inside the other.
    Members(Vec<String>),
    /// Behind a dot of this object.
    Collection(ScriptObject, String),
    Call(&'static Method),
}

/// What there is to choose from at the cursor.
#[derive(Debug, Default)]
pub struct Offers {
    pub list: Vec<Offer>,
    /// Where the fields among them come from.
    pub origin: Option<Arc<Origin>>,
}

impl Offers {
    pub fn and(mut self, others: impl Iterator<Item = Offer>) -> Self {
        self.list.extend(others);
        self
    }
}

impl FromIterator<Offer> for Offers {
    fn from_iter<T: IntoIterator<Item = Offer>>(offers: T) -> Self {
        Self {
            list: offers.into_iter().collect(),
            origin: None,
        }
    }
}

impl Ranked for Offer {
    fn kind(&self) -> SuggestionKind {
        self.kind
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn name_start(&self) -> usize {
        self.name_start
    }

    /// So that `shipping` comes before `shipping.method`.
    fn length(&self, fitting: &str) -> usize {
        fitting.len()
    }
}

impl Offer {
    fn new((kind, label): (SuggestionKind, &str), writes: Writes) -> Self {
        Self {
            kind,
            label: shown(label),
            name_start: 0,
            detail: String::new(),
            writes,
        }
    }

    pub fn operator(name: &str) -> Self {
        Self::new(
            (SuggestionKind::Keyword, name),
            Writes::Key(name.to_owned()),
        )
    }

    pub fn method(method: &'static Method) -> Self {
        Self {
            detail: format!("({})", method.parameters.join(", ")),
            ..Self::new(
                (SuggestionKind::Function, method.name),
                Writes::Call(method),
            )
        }
    }

    /// A collection behind a dot.
    pub fn collection((name, detail): (&str, &str), object: ScriptObject) -> Self {
        Self {
            detail: detail.to_owned(),
            ..Self::new(
                (SuggestionKind::Table, name),
                Writes::Collection(object, name.to_owned()),
            )
        }
    }

    /// The name of a collection or a database, as a text.
    pub fn place((name, detail): (&str, &str)) -> Self {
        Self {
            detail: detail.to_owned(),
            ..Self::new((SuggestionKind::Table, name), Writes::Text(name.to_owned()))
        }
    }

    pub fn key(path: &Path<'_>) -> Self {
        Self::field((path, ""), Writes::Key)
    }

    /// The path of a field as a text, with `$` in front where it stands for the value.
    pub fn path(path: &Path<'_>, prefix: &str) -> Self {
        Self::field((path, prefix), Writes::Text)
    }

    pub fn member(path: &Path<'_>) -> Self {
        let names = path.names.iter().map(|name| (*name).to_owned()).collect();
        Self::field((path, ""), |_| Writes::Members(names))
    }

    fn field((path, prefix): (&Path<'_>, &str), writes: impl FnOnce(String) -> Writes) -> Self {
        let text = format!("{prefix}{}", path.names.join("."));
        let name = path.names.last().map_or(0, |name| shown(name).len());
        let offer = Self::new((SuggestionKind::Column, &text), writes(text.clone()));
        Self {
            name_start: offer.label.len() - name,
            detail: detail(path),
            ..offer
        }
    }

    /// `None` for a value that cannot be written here.
    pub fn value(value: &Value, quoted: Option<&Quoted<'_>>) -> Option<Self> {
        let kind = SuggestionKind::Answer;
        if let (Value::Text(text), Some(_)) = (value, quoted) {
            return Some(Self::new((kind, text), Writes::Text(text.clone())));
        }
        if quoted.is_some() {
            return None;
        }
        let code = to_shell_text(value).ok()?;
        Some(Self {
            name_start: usize::from(code.starts_with('"')),
            ..Self::new((kind, &code), Writes::Code(code.clone()))
        })
    }

    fn suggestion(
        self,
        (word, ends): (&Word<'_>, &Ends),
        (text, typed): (&str, &Typed),
    ) -> Suggestion {
        Suggestion {
            kind: self.kind,
            matched: matched((&self.label, self.name_start), typed),
            inserts: match &word.quoted {
                Some(quoted) => self.writes.in_quotes((word, quoted), text),
                None => self.writes.in_code((word, ends), text),
            },
            detail: self.detail,
            subject: None,
            label: self.label,
        }
    }
}

/// Where the name at the cursor ends, for what can take its place in code. `None` when a part of
/// the name would be left, so that something else is written than what the popup shows.
struct Ends {
    name: usize,
    path: Option<usize>,
    collection: Option<usize>,
}

impl Ends {
    fn find(word: &Word<'_>, text: &str) -> Self {
        let name = word.replaces.end;
        Self {
            name,
            path: end_of_path(text, name, |_| false),
            collection: end_of_path(text, name, |it| ScriptObject::Collection.has(it)),
        }
    }
}

impl Writes {
    fn end(&self, ends: &Ends) -> Option<usize> {
        match self {
            Self::Call(_) => Some(ends.name),
            Self::Members(names) if names.len() == 1 => Some(ends.name),
            Self::Collection(..) => ends.collection,
            Self::Members(_) | Self::Key(_) | Self::Text(_) | Self::Code(_) => ends.path,
        }
    }

    fn in_code(&self, (word, ends): (&Word<'_>, &Ends), text: &str) -> Insertion {
        let replaces = word.replaces.start..self.end(ends).unwrap_or(ends.name);
        let (text, inside, replaces) = match self {
            Self::Key(name) => (field_name_text(name), 0, replaces),
            Self::Text(text) => (quoted(text), 0, replaces),
            Self::Code(code) => (code.clone(), 0, replaces),
            Self::Collection(object, name) if can_be_member(name, *object) => {
                (name.clone(), 0, replaces)
            }
            Self::Collection(_, name) => (format!("getCollection({})", quoted(name)), 0, replaces),
            Self::Call(method) if word.is_called => (method.name.to_owned(), 0, replaces),
            Self::Call(method) => (
                format!("{}()", method.name),
                usize::from(!method.parameters.is_empty()),
                replaces,
            ),
            Self::Members(names) => {
                let members = names.iter().map(|name| match is_identifier(name) {
                    true => format!(".{name}"),
                    false => format!("[{}]", quoted(name)),
                });
                let members = members.collect::<String>();
                match members.strip_prefix('.') {
                    Some(members) => (members.to_owned(), 0, replaces),
                    None => (members, 0, without_dot(text, replaces)),
                }
            }
        };
        Insertion {
            cursor: text.len() - inside,
            replaces,
            text,
        }
    }

    fn in_quotes(&self, (word, quoted): (&Word<'_>, &Quoted<'_>), text: &str) -> Insertion {
        let written = match self {
            Self::Key(text) | Self::Text(text) | Self::Code(text) | Self::Collection(_, text) => {
                escaped(text, quoted.quote)
            }
            Self::Members(names) => escaped(&names.join("."), quoted.quote),
            Self::Call(method) => method.name.to_owned(),
        };
        let start = word.replaces.start;
        let end = word.end();
        let is_followed = text[end..].starts_with(quoted.quote);
        let closing = if is_followed || quoted.is_open {
            quoted.quote.to_string()
        } else {
            String::new()
        };
        let end = end + if is_followed { closing.len() } else { 0 };
        if let Some(name) = self.computed_name() {
            return Insertion {
                replaces: start - quoted.quote.len_utf8()..end,
                cursor: name.len(),
                text: name,
            };
        }
        let written = format!("{written}{closing}");
        Insertion {
            replaces: start..end,
            cursor: written.len(),
            text: written,
        }
    }

    /// `["__proto__"]`, which makes a field where quotes alone would not.
    fn computed_name(&self) -> Option<String> {
        match self {
            Self::Key(name) => Some(field_name_text(name)).filter(|name| name.starts_with('[')),
            Self::Text(_)
            | Self::Code(_)
            | Self::Members(_)
            | Self::Collection(..)
            | Self::Call(_) => None,
        }
    }

    fn is_text(&self, whole: &str) -> bool {
        match self {
            Self::Key(text) | Self::Text(text) => text == whole,
            Self::Members(names) => names.join(".") == whole,
            Self::Code(_) | Self::Collection(..) | Self::Call(_) => false,
        }
    }
}

/// Best first.
pub fn best(
    mut offers: Vec<Offer>,
    (word, text): (Word<'_>, &str),
    usage: &Usage,
) -> Vec<Suggestion> {
    let ends = Ends::find(&word, text);
    match &word.quoted {
        None => offers.retain(|offer| offer.writes.end(&ends).is_some()),
        Some(quoted) => {
            let is_offered = |whole: &str| offers.iter().any(|it| it.writes.is_text(whole));
            // Only all of it can go, and not when it can be a part of the script
            let can_go = quoted.whole.is_none_or(|it| is_path(it) || is_offered(it));
            if !can_go || text[word.end()..].starts_with(['.', '-']) {
                return vec![];
            }
        }
    }
    let typed = Typed::new(word.typed);
    rank::best((offers, &typed), usage)
        .map(|offer| offer.suggestion((&word, &ends), (text, &typed)))
        .collect()
}

/// `string, 98%`
fn detail(path: &Path<'_>) -> String {
    let share = path.share.map(|share| match share {
        ..0.01 => "<1%".to_owned(),
        // Not all of them, however close
        0.99..1. => "99%".to_owned(),
        _ => format!("{:.0}%", share * 100.),
    });
    let types = Some(path.part.types.clone()).filter(|types| !types.is_empty());
    let parts: Vec<_> = types.into_iter().chain(share).collect();
    parts.join(", ")
}

/// A name can hold anything, and a row in the list is one line.
fn shown(name: &str) -> String {
    name.replace(char::is_control, " ")
}

pub fn is_member_of_all(name: &str) -> bool {
    MEMBERS_OF_ALL.contains(&name)
}

fn can_be_member(collection: &str, object: ScriptObject) -> bool {
    let mut names = collection.split('.');
    let first = names.next().unwrap_or_default();
    collection
        .split('.')
        .all(|name| is_identifier(name) && !is_member_of_all(name))
        && !object.has(first)
        && names.all(|name| !ScriptObject::Collection.has(name))
}

pub fn quoted(text: &str) -> String {
    format!("\"{}\"", escaped(text, '"'))
}

/// Between these quotes in JavaScript.
fn escaped(text: &str, quote: char) -> String {
    let mut written = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            _ if character == quote => written.extend(['\\', quote]),
            _ if character.is_control() => {
                written.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            _ => written.push(character),
        }
    }
    written
}

/// `user["first name"]` has no dot, but `user?.["first name"]` does.
fn without_dot(text: &str, replaces: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let before = text[..replaces.start].trim_end();
    let start = match before.strip_suffix('.') {
        Some(object) if !object.ends_with('?') => object.len(),
        Some(_) | None => replaces.start,
    };
    start..replaces.end
}
