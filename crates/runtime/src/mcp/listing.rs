//! What agents see of connections, tables and collections.

use datawicket_access::Effect;
use datawicket_core::{
    catalog::{
        CatalogObject, Enforces, Field, Index, ObjectKind, PathKind, Relation, RelationSource,
    },
    connection::Environment,
    engine::DatabaseChoice,
};
use serde::Serialize;
use serde_json::{
    Error,
    value::{RawValue, to_raw_value},
};

use super::{
    answer::{Answer, Kind},
    names::{Choice, NotFound, closest, labels, object_name},
    room::{LONGEST_TEXT, Room, cut, document_value},
};
use crate::{
    EngineRegistry,
    broker::{Described, VisibleConnection},
};

const MOST_OBJECTS: usize = 100;

/// Everything about a connection that leaves the app.
#[derive(Serialize)]
struct Connection<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    engine: &'a str,
    environment: Environment,
    read: Effect,
    change: Effect,
    high_risk: Effect,
}

#[derive(Serialize)]
struct Connections {
    connections: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
struct Object<'a> {
    name: &'a str,
    kind: ObjectKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_rows: Option<u64>,
}

#[derive(Serialize)]
struct Objects {
    objects: Vec<Box<RawValue>>,
    /// How many more there are.
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<usize>,
}

#[derive(Serialize, Default)]
struct Suggestions {
    #[serde(skip_serializing_if = "Option::is_none")]
    did_you_mean: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    choose_from: Vec<Box<RawValue>>,
    /// How many more there are to choose from.
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<usize>,
}

#[derive(Serialize)]
struct Detail {
    name: String,
    kind: ObjectKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_rows: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
    /// Present when nobody declared the fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    sampled_documents: Option<u64>,
    fields: Vec<Box<RawValue>>,
    /// Left out when the server did not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    indexes: Option<Vec<Box<RawValue>>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    relations: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
struct FieldShown<'a> {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    names_differ: Option<bool>,
    types: Vec<TypeShown<'a>>,
    nullable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary_key: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    present_in: Option<String>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    allowed_values: &'a [String],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    examples: Vec<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<[Box<RawValue>; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
}

/// The share is left out when there is only one type.
#[derive(Serialize)]
#[serde(untagged)]
enum TypeShown<'a> {
    Only(&'a str),
    Among { name: &'a str, share: String },
}

#[derive(Serialize)]
struct IndexShown<'a> {
    name: &'a str,
    definition: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    enforces: Option<Enforces>,
    /// Whether queries use it.
    usable: bool,
}

#[derive(Serialize)]
struct RelationShown<'a> {
    from: String,
    from_fields: &'a [String],
    to: String,
    to_fields: &'a [String],
    source: RelationSource,
}

pub(super) fn connections(
    (choices, engines): (&[Choice<VisibleConnection>], &EngineRegistry),
) -> Result<Answer, Error> {
    if choices.is_empty() {
        let words =
            "The user lets you see no connections. Ask them to add some for you in DataWicket.";
        return Ok(Answer::plain((Kind::Fine, words)));
    }
    let connections = choices.iter().map(|choice| {
        let VisibleConnection {
            connection, levels, ..
        } = &choice.item;
        let engine = engines.find(&connection.engine);
        to_raw_value(&Connection {
            name: &choice.label,
            engine: engine.map_or(&connection.engine.0, |engine| engine.descriptor().name),
            environment: connection.environment,
            read: levels.read,
            change: levels.change,
            high_risk: levels.high,
        })
    });
    let mut room = Room::new();
    let connections = room.fill(connections)?;
    let words = match room.is_cut {
        true => {
            "These are the first of your connections. The rest did not fit. Next, call list_objects for one of them."
        }
        false => "These are your connections. Next, call list_objects for one of them.",
    };
    Answer::with_data((Kind::Fine, words, &Connections { connections }))
}

pub(super) fn no_such_connection(why: NotFound) -> Result<Answer, Error> {
    not_found((
        why,
        "There is no connection with this name. Call list_connections to see what you can use.",
        "More than one connection has this name. Choose one of these. When two of them are the same, ask the user to rename one.",
    ))
}

pub(super) fn no_such_object(why: NotFound) -> Result<Answer, Error> {
    not_found((
        why,
        "There is no table, view or collection with this name. Use list_objects with search to find it.",
        "More than one object has this name. Choose one of these.",
    ))
}

fn not_found((why, unknown, several): (NotFound, &str, &str)) -> Result<Answer, Error> {
    let (words, suggestions) = match why {
        NotFound::Unknown { closest } => (unknown, Suggestions::meant(closest)),
        NotFound::Several(labels) => {
            let choose_from = Room::new().fill(labels.iter().map(to_raw_value))?;
            let suggestions = Suggestions {
                more: more_than((labels.len(), choose_from.len())),
                choose_from,
                ..Suggestions::default()
            };
            (several, suggestions)
        }
    };
    Answer::with_data((Kind::Problem, words, &suggestions))
}

pub(super) fn objects(
    (choices, search): (&[Choice<CatalogObject>], Option<&str>),
) -> Result<Answer, Error> {
    let wanted = search.unwrap_or_default().to_lowercase();
    let is_wanted = |choice: &&Choice<_>| choice.label.to_lowercase().contains(&wanted);
    let found: Vec<_> = choices.iter().filter(is_wanted).collect();
    if found.is_empty() {
        let suggestions = Suggestions::meant(closest((labels(choices), &wanted)));
        let words = match search {
            Some(_) => {
                "Nothing has a name that contains this. Search for less of it, or leave search out."
            }
            None => "There are no tables, views or collections here.",
        };
        return Answer::with_data((Kind::Fine, words, &suggestions));
    }
    let shown = found.iter().take(MOST_OBJECTS).map(|choice| {
        to_raw_value(&Object {
            name: &choice.label,
            kind: choice.item.object.kind,
            estimated_rows: choice.item.estimated_rows,
        })
    });
    let objects = Room::new().fill(shown)?;
    let objects = Objects {
        more: more_than((found.len(), objects.len())),
        objects,
    };
    let words = match (objects.more, search) {
        (Some(_), _) => "These are the first ones. Use search to find the others.",
        (None, Some(_)) => "These are all whose name contains what you searched for.",
        (None, None) => "These are all there are.",
    };
    let words = format!(
        "{words} \"estimated_rows\" is only an estimate, and is left out where there is none."
    );
    Answer::with_data((Kind::Fine, &words, &objects))
}

fn more_than((all, shown): (usize, usize)) -> Option<usize> {
    (all > shown).then(|| all - shown)
}

impl Suggestions {
    fn meant(did_you_mean: Option<String>) -> Self {
        Self {
            did_you_mean,
            ..Self::default()
        }
    }
}

pub(super) fn detail(
    (described, databases): (&Described, DatabaseChoice),
) -> Result<Answer, Error> {
    let Described { detail, connection } = described;
    let environment = connection.environment;
    let comment = detail.comment.as_deref();
    let shown = Detail {
        name: object_name((&detail.object, databases)),
        kind: detail.object.kind,
        estimated_rows: detail.estimated_rows,
        comment: comment.map(|comment| cut((comment, LONGEST_TEXT))),
        sampled_documents: detail.sampled_documents,
        fields: vec![],
        indexes: None,
        relations: vec![],
    };
    let mut room = Room::new();
    room.reserve(&shown)?;
    let fields = detail.fields.iter();
    let fields = fields.map(|field| to_raw_value(&FieldShown::new((field, environment))?));
    let indexes = detail.indexes.as_ref().map(|indexes| {
        let indexes = indexes.iter().map(IndexShown::from);
        indexes.map(|index| to_raw_value(&index))
    });
    let relations = detail.relations.iter();
    let relations = relations.map(|relation| RelationShown::new((relation, databases)));
    let shown = Detail {
        fields: room.fill(fields)?,
        indexes: indexes.map(|indexes| room.fill(indexes)).transpose()?,
        relations: room.fill(relations.map(|relation| to_raw_value(&relation)))?,
        ..shown
    };
    let mut words = vec![];
    if detail.fields.iter().any(names_differ) {
        words.push(
            "In a field with \"names_differ\", a * stands for names that differ in each document.",
        );
    }
    if detail.indexes.is_none() {
        words.push("The server did not say which indexes there are.");
    }
    words.push(match room.is_cut {
        true => "This is the first part. The rest did not fit.",
        false => "Next, use run_query.",
    });
    Answer::with_data((Kind::Fine, &words.join(" "), &shown))
}

fn names_differ(field: &Field) -> bool {
    match field.path_kind {
        PathKind::OneField => false,
        PathKind::MergedNames => true,
    }
}

impl<'a> FieldShown<'a> {
    fn new((field, environment): (&'a Field, Environment)) -> Result<Self, Error> {
        // They are real data, which on production nobody agreed to show.
        let (examples, range) = match environment {
            Environment::Production => (&[][..], None),
            Environment::Development | Environment::Staging => {
                (&*field.examples, field.range.as_ref())
            }
        };
        let comment = field.comment.as_deref();
        let examples: Result<_, _> = examples.iter().map(document_value).collect();
        let range = range.map(|range| {
            let ends = (
                document_value(&range.smallest)?,
                document_value(&range.largest)?,
            );
            Ok(<[_; 2]>::from(ends))
        });
        Ok(Self {
            name: field.path.join("."),
            names_differ: names_differ(field).then_some(true),
            types: TypeShown::all_of(field),
            nullable: field.nullable,
            default: field.default.as_deref(),
            primary_key: field.in_primary_key.then_some(true),
            present_in: (field.presence < 1.).then(|| percent(field.presence)),
            allowed_values: &field.allowed_values,
            examples: examples?,
            range: range.transpose()?,
            comment: comment.map(|comment| cut((comment, LONGEST_TEXT))),
        })
    }
}

impl<'a> TypeShown<'a> {
    fn all_of(field: &'a Field) -> Vec<Self> {
        if let [only] = &*field.types {
            return vec![Self::Only(&only.name)];
        }
        let types = field.types.iter().map(|one| Self::Among {
            name: &one.name,
            share: percent(one.share),
        });
        types.collect()
    }
}

fn percent(share: f64) -> String {
    format!("{:.0}%", share * 100.)
}

impl<'a> From<&'a Index> for IndexShown<'a> {
    fn from(index: &'a Index) -> Self {
        Self {
            name: &index.name,
            definition: &index.definition,
            enforces: index.enforces,
            usable: index.usable,
        }
    }
}

impl<'a> RelationShown<'a> {
    fn new((relation, databases): (&'a Relation, DatabaseChoice)) -> Self {
        Self {
            from: object_name((&relation.from, databases)),
            from_fields: &relation.from_fields,
            to: object_name((&relation.to, databases)),
            to_fields: &relation.to_fields,
            source: relation.source,
        }
    }
}
