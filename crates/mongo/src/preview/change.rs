use datawicket_core::{catalog::ObjectKind, operation::Operation};
use mongodb::bson::{Bson, Document};

use crate::{
    catalog::{Namespace, bracketed},
    script::Reach,
};

const ONLY_FIND: &str = "sort";

/// A change as it is written in a script, such as `db.carts.deleteMany({ status: "open" })`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct WrittenChange {
    pub namespace: Namespace,
    pub reach: Reach,
    pub filter: Document,
    /// `None` for a delete.
    pub update: Option<Bson>,
    pub options: Document,
}

/// A step of `db.getCollection("carts").deleteMany({})`.
enum Step<'a> {
    Name(String),
    Call(&'a str, Vec<Bson>),
}

impl WrittenChange {
    /// `None` for anything but one such change, with values that are written out. Nothing runs
    /// the source to find out.
    pub(super) fn of(operation: &Operation, default_database: &str) -> Option<Self> {
        let change = Self::read(&operation.source, default_database)?;
        let object = change.namespace.object(ObjectKind::Collection);
        // What a script has found out about the operation is right, whatever its source reads like
        let is_same = operation.objects.first().is_none_or(|main| *main == object);
        is_same.then_some(change)
    }

    fn read(source: &str, default_database: &str) -> Option<Self> {
        let mut steps = steps(source)?;
        let Step::Call(method, arguments) = steps.pop()? else {
            return None;
        };
        let namespace = namespace(steps, default_database)?;
        let mut arguments = arguments.into_iter();
        let filter = document(arguments.next()?)?;
        let (reach, update) = match method {
            "updateOne" => (Reach::One, Some(arguments.next()?)),
            "updateMany" => (Reach::Many, Some(arguments.next()?)),
            "deleteOne" => (Reach::One, None),
            "deleteMany" => (Reach::Many, None),
            _ => return None,
        };
        let options = arguments.next().map_or(Some(Document::new()), document)?;
        arguments.next().is_none().then_some(Self {
            namespace,
            reach,
            filter,
            update,
            options,
        })
    }

    pub(super) fn upserts(&self) -> bool {
        let asked = self.options.get("upsert");
        asked.is_some_and(|asked| *asked != Bson::Boolean(false))
    }

    /// The options that say which documents a change finds, for a count. `None` when there is one
    /// that may change it in another way.
    pub(super) fn count_options(&self) -> Option<Document> {
        let mut options = Document::new();
        for (name, value) in &self.options {
            match name.as_str() {
                "collation" | "hint" => {
                    options.insert(name, value);
                }
                ONLY_FIND | "arrayFilters" | "upsert" | "writeConcern" => {}
                _ => return None,
            }
        }
        Some(options)
    }

    /// The same for reading the documents.
    pub(super) fn find_options(&self) -> Option<Document> {
        let mut options = self.count_options()?;
        if let Some(sort) = self.options.get(ONLY_FIND) {
            options.insert(ONLY_FIND, sort);
        }
        Some(options)
    }
}

/// `carts` for `db.getCollection("carts")`, with its database when that is written as well.
pub(crate) fn written_collection(source: &str) -> Option<String> {
    let Namespace {
        database,
        collection,
    } = namespace(steps(source)?, "")?;
    Some(match database.as_str() {
        "" => collection,
        database => format!("{database}.{collection}"),
    })
}

fn steps(source: &str) -> Option<Vec<Step<'_>>> {
    if source.contains(ends_or_starts_differently) || has_rounded_number(source) {
        return None;
    }
    let mut left = source.trim().strip_prefix("db")?.trim_start();
    let mut steps = vec![];
    while !matches!(left, "" | ";") {
        let step;
        (step, left) = match left.strip_prefix('.') {
            Some(named) => named_step(named.trim_start())?,
            None => name_in_brackets(left)?,
        };
        left = left.trim_start();
        steps.push(step);
    }
    Some(steps)
}

/// `carts` or `deleteMany({})`.
fn named_step(left: &str) -> Option<(Step<'_>, &str)> {
    let end = left.find(|next: char| !(next.is_ascii_alphanumeric() || "_$".contains(next)));
    let (name, left) = left.split_at(end.unwrap_or(left.len()));
    if !left.trim_start().starts_with('(') {
        return (!name.is_empty()).then(|| (Step::Name(name.to_owned()), left));
    }
    let (arguments, left) = bracketed(left.trim_start())?;
    Some((Step::Call(name, arguments), left))
}

/// `["carts"]`.
fn name_in_brackets(left: &str) -> Option<(Step<'_>, &str)> {
    let (names, left) = left.starts_with('[').then(|| bracketed(left))??;
    Some((Step::Name(only_text(&names)?), left))
}

fn namespace(steps: Vec<Step<'_>>, default_database: &str) -> Option<Namespace> {
    let mut database = default_database.to_owned();
    let mut names = vec![];
    for step in steps {
        match step {
            Step::Name(name) => names.push(name),
            Step::Call("getCollection", arguments) => names.push(only_text(&arguments)?),
            Step::Call("getSiblingDB", arguments) if names.is_empty() => {
                database = only_text(&arguments)?;
            }
            Step::Call(..) => return None,
        }
    }
    (!names.is_empty()).then(|| Namespace {
        database,
        collection: names.join("."),
    })
}

fn only_text(values: &[Bson]) -> Option<String> {
    match values {
        [Bson::String(text)] => Some(text.clone()),
        _ => None,
    }
}

fn document(value: Bson) -> Option<Document> {
    let Bson::Document(document) = value else {
        return None;
    };
    Some(document)
}

/// Characters that end a line in a script but not for our reader, or are blank only for one of
/// them. A comment could end somewhere else.
fn ends_or_starts_differently(character: char) -> bool {
    matches!(character, '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// A script rounds whole numbers this long, and our reader does not. In quotes they are safe.
fn has_rounded_number(source: &str) -> bool {
    const LONG: usize = 16;
    let is_digit = |byte: &u8| byte.is_ascii_digit();
    let bytes = source.as_bytes();
    bytes.windows(LONG + 1).any(|run| {
        let (before, digits) = (run[0], &run[1..]);
        digits.iter().all(is_digit) && !is_digit(&before) && !b"\"'".contains(&before)
    })
}
