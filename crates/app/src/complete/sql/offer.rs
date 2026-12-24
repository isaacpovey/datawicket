use std::borrow::Cow;

use datawicket_core::catalog::Field;

use super::{
    catalog::{Function, Table},
    query::{Column, Declared, Source},
    statement::unquoted,
};
use crate::complete::{Subject, SuggestionKind};

/// Something that may fit, before it is compared with what was typed.
pub struct Offer<'a> {
    pub kind: SuggestionKind,
    pub label: Cow<'a, str>,
    /// Where the name starts in the label, after a schema, a table or a quote.
    pub name: usize,
    pub detail: Cow<'a, str>,
    pub writes: Writes<'a>,
    pub subject: Option<SubjectOf<'a>>,
}

pub enum Writes<'a> {
    /// The label, as it is.
    Label,
    /// Names with a dot between them, and quotes where they need them.
    Names(Vec<Cow<'a, str>>),
    Call(&'a Function),
}

impl Offer<'_> {
    /// Whether this is it, in its quotes.
    pub fn is_written(&self, source: &str) -> bool {
        match &self.writes {
            Writes::Label => self.label == source,
            Writes::Names(names) => {
                let name = unquoted(source, '"');
                source.starts_with('"') && names.last() == Some(&name)
            }
            Writes::Call(_) => false,
        }
    }
}

#[derive(Clone, Copy)]
pub enum SubjectOf<'a> {
    Table(&'a Table),
    Column(Declared<'a>),
    Function(&'a Function),
}

impl SubjectOf<'_> {
    pub fn owned(self) -> Subject {
        match self {
            Self::Table(table) => Subject::Table(table.object.object.clone()),
            Self::Column(column) => column.subject(),
            Self::Function(function) => Subject::Function(function.name.clone()),
        }
    }
}

pub fn offer<'a>(kind: SuggestionKind, label: impl Into<Cow<'a, str>>) -> Offer<'a> {
    Offer {
        kind,
        label: label.into(),
        name: 0,
        detail: "".into(),
        writes: Writes::Label,
        subject: None,
    }
}

pub fn offer_keywords<'a>(lists: &[&'static [&'static str]]) -> Vec<Offer<'a>> {
    let words = lists.iter().copied().flatten();
    words
        .map(|word| offer(SuggestionKind::Keyword, *word))
        .collect()
}

pub fn offer_column<'a>(column: &Column<'a>, source: Option<&Cow<'a, str>>) -> Offer<'a> {
    let names: Vec<_> = source.into_iter().chain([&column.name]).cloned().collect();
    Offer {
        name: names.concat().len() + names.len() - 1 - column.name.len(),
        detail: column.from.map_or("".into(), |from| short_type(from.field)),
        subject: column.from.map(SubjectOf::Column),
        writes: Writes::Names(names.clone()),
        ..offer(SuggestionKind::Column, names.join("."))
    }
}

pub fn bare_columns<'a>(source: &Source<'a>) -> Vec<Offer<'a>> {
    let columns = source.columns.iter();
    columns.map(|column| offer_column(column, None)).collect()
}

/// With as many parts of its name as asked for.
pub fn offer_table(table: &Table, parts: usize) -> Offer<'_> {
    let path = &table.object.object.path;
    let names = &path[path.len().saturating_sub(parts)..];
    let label = names.join(".");
    Offer {
        name: label.len() - table.name().len(),
        detail: table.kind().into(),
        writes: Writes::Names(names.iter().map(Into::into).collect()),
        subject: Some(SubjectOf::Table(table)),
        ..offer(SuggestionKind::Table, label)
    }
}

pub fn offer_function(function: &Function) -> Offer<'_> {
    let first = function.signatures.first();
    let arguments = first.map_or("", |signature| &signature.arguments);
    Offer {
        name: function.name.rfind('.').map_or(0, |dot| dot + 1),
        detail: format!("({arguments})").into(),
        writes: Writes::Call(function),
        subject: Some(SubjectOf::Function(function)),
        ..offer(SuggestionKind::Function, &*function.name)
    }
}

/// The names that Postgres itself uses are shorter than the ones it prints.
pub fn short_type(field: &Field) -> Cow<'_, str> {
    const SHORTER: &[(&str, &str)] = &[
        ("bigint", "int8"),
        ("integer", "int4"),
        ("smallint", "int2"),
        ("double precision", "float8"),
        ("real", "float4"),
        ("boolean", "bool"),
        ("character varying", "varchar"),
        ("character", "char"),
    ];
    let name = field.types.first().map_or("", |share| &*share.name);
    if let Some((time, zone)) = ["timestamp", "time"]
        .into_iter()
        .find_map(|time| Some((time, name.strip_prefix(time)?)))
    {
        return match zone.split_once(" with") {
            Some((precision, "out time zone")) => format!("{time}{precision}").into(),
            Some((precision, rest)) => {
                let array = rest.strip_prefix(" time zone").unwrap_or_default();
                format!("{time}tz{precision}{array}").into()
            }
            None => name.into(),
        };
    }
    let shorter = SHORTER.iter().find_map(|(long, short)| {
        let rest = name.strip_prefix(long)?;
        let is_whole = rest.is_empty() || rest.starts_with(['(', '[']);
        is_whole.then(|| format!("{short}{rest}").into())
    });
    shorter.unwrap_or(name.into())
}
