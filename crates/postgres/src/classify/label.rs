use std::collections::{BTreeSet, HashMap, HashSet};

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    operation::{Operation, Risk, Trait},
};

use super::{
    contents::{Contents, Execution, Kind, LOCKS_ROWS, Name, plain},
    facts::{Facts, Function, Origin, Reached, Relation, RelationKind, Settings, Thing},
};

/// Built in and marked volatile, but only for returning something else each time. Older
/// versions mark `timezone` this way by mistake, and `at time zone` calls it.
const HARMLESS: &[&str] = &[
    "array_sample",
    "array_shuffle",
    "clock_timestamp",
    "gen_random_uuid",
    "pg_database_size",
    "pg_indexes_size",
    "pg_relation_size",
    "pg_table_size",
    "pg_total_relation_size",
    "random",
    "random_normal",
    "timeofday",
    "timezone",
    "uuidv4",
    "uuidv7",
];

/// Built in and not marked volatile, but they run the views and policies of a table, or the
/// checks of a type, that is named in an argument, where nothing here can see it.
const READS_BY_NAME: &[&str] = &[
    "database_to_xml",
    "database_to_xml_and_xmlschema",
    "pg_input_error_info",
    "pg_input_is_valid",
    "schema_to_xml",
    "schema_to_xml_and_xmlschema",
    "table_to_xml",
    "table_to_xml_and_xmlschema",
];

/// What calling a function can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Nothing,
    /// Its author says it changes nothing.
    ClaimsNothing,
    ChangesData,
    /// Neither a rollback nor a read-only transaction may stop it.
    Anything,
}

impl Function {
    fn effect(&self) -> Effect {
        let is_in = |names: &[&str]| names.contains(&self.name.as_str());
        match (self.origin, self.is_volatile) {
            (Origin::BuiltIn, true) if is_in(HARMLESS) => Effect::Nothing,
            (Origin::BuiltIn, false) if is_in(READS_BY_NAME) => Effect::Anything,
            (Origin::BuiltIn, false) => Effect::Nothing,
            (Origin::TrustedLanguage | Origin::UntrustedLanguage, false) => Effect::ClaimsNothing,
            (Origin::TrustedLanguage, true) => Effect::ChangesData,
            (Origin::BuiltIn | Origin::UntrustedLanguage, true) => Effect::Anything,
        }
    }
}

/// Puts what the statement says and what the server knows together. Without `facts` the
/// statement must not need any.
pub(crate) fn label(source: &str, contents: Contents, facts: Option<&Facts>) -> Operation {
    let labelled = match facts {
        None => Labelled {
            contents,
            objects: vec![],
        },
        Some(facts) if is_read_alike(source, &facts.settings) => Labelled::new(contents, facts),
        Some(_) => Labelled {
            contents: Contents::not_understood(),
            objects: vec![],
        },
    };
    Operation {
        summary: labelled.contents.summary(),
        source: source.to_owned(),
        risk: labelled.contents.risk,
        objects: labelled.objects,
        traits: labelled.contents.traits,
    }
}

/// Whether the server splits the text into words the way the parser did.
fn is_read_alike(source: &str, settings: &Settings) -> bool {
    (settings.backslashes_are_plain || !source.contains('\\'))
        && (settings.is_utf8 || source.is_ascii())
}

/// `false` when the text alone says everything. Then it can be labelled in a transaction
/// that failed, where the server answers nothing and only a `rollback` helps.
pub(crate) fn needs_facts(source: &str, contents: &Contents) -> bool {
    !contents.names.is_empty() || !source.is_ascii() || source.contains('\\')
}

struct Labelled {
    contents: Contents,
    objects: Vec<ObjectRef>,
}

impl Labelled {
    fn new(mut contents: Contents, facts: &Facts) -> Self {
        for reached in &facts.reached {
            let kind = reached
                .place
                .and_then(|place| contents.names.get(place))
                .map(|name| name.kind);
            match &reached.thing {
                Thing::Function(function) => add_function(&mut contents, (kind, function)),
                Thing::Relation(relation) => add_relation(&mut contents, (kind, relation)),
                Thing::RowLock => add_row_lock(&mut contents),
                Thing::Type => {}
            }
        }
        if calls_unknown_function(&contents.names, &facts.reached) {
            contents.add_unknown();
        }
        let objects = objects(&contents.names, facts);
        Self { contents, objects }
    }
}

fn add_function(contents: &mut Contents, (kind, function): (Option<Kind>, &Function)) {
    // The planner may call the others to learn their result.
    if contents.execution == Execution::OnlyPlanned && function.is_volatile {
        return;
    }
    let risk = match function.effect() {
        Effect::Nothing => return,
        Effect::ClaimsNothing if is_guess(kind) => return,
        Effect::ClaimsNothing => Risk::Read,
        Effect::ChangesData => Risk::Change,
        Effect::Anything => Risk::High,
    };
    contents.add_risk(risk);
    contents.traits.insert(Trait::HiddenEffects);
    if risk > Risk::Read {
        contents.add_effect(format!("call {}", plain(&function.name)));
    }
}

/// Every `=` finds every operator called `=`, whatever its types. That is worth a higher risk
/// when one of them is volatile, but not a warning on nearly every statement.
fn is_guess(kind: Option<Kind>) -> bool {
    match kind {
        None | Some(Kind::Operator | Kind::Type | Kind::Field) => true,
        Some(
            Kind::Relation
            | Kind::Target
            | Kind::Object
            | Kind::Shadowed
            | Kind::Function
            | Kind::KeywordFunction
            | Kind::Schema
            | Kind::Database,
        ) => false,
    }
}

fn add_relation(contents: &mut Contents, (kind, relation): (Option<Kind>, &Relation)) {
    let runs_triggers = kind == Some(Kind::Target)
        && relation.reacts_to_changes
        && contents.execution == Execution::Runs;
    if runs_triggers || relation.kind == RelationKind::ForeignTable {
        contents.traits.insert(Trait::HiddenEffects);
    }
}

fn add_row_lock(contents: &mut Contents) {
    if contents.execution == Execution::Runs {
        contents.add_risk(Risk::Change);
        contents.traits.insert(Trait::HiddenEffects);
        contents.add_effect(LOCKS_ROWS.to_owned());
    }
}

fn calls_unknown_function(names: &[Name], reached: &[Reached]) -> bool {
    let found: HashSet<_> = reached.iter().filter_map(|reached| reached.place).collect();
    names
        .iter()
        .enumerate()
        .any(|(place, name)| name.kind == Kind::Function && !found.contains(&place))
}

fn objects(names: &[Name], facts: &Facts) -> Vec<ObjectRef> {
    let settings = &facts.settings;
    let named: HashMap<_, _> = facts.reached.iter().filter_map(named_relation).collect();
    let objects: BTreeSet<_> = names
        .iter()
        .enumerate()
        .filter_map(|(place, name)| match name.kind {
            Kind::Relation | Kind::Target | Kind::Object => match named.get(&place) {
                Some(relation) => Some(existing(settings, relation)),
                None => new_table(settings, name),
            },
            Kind::Schema => Some(ObjectRef {
                kind: ObjectKind::Schema,
                path: vec![settings.database.clone(), name.name.clone()],
            }),
            Kind::Database => Some(ObjectRef {
                kind: ObjectKind::Database,
                path: vec![name.name.clone()],
            }),
            Kind::Shadowed
            | Kind::Function
            | Kind::KeywordFunction
            | Kind::Field
            | Kind::Operator
            | Kind::Type => None,
        })
        .collect();
    objects.into_iter().collect()
}

fn named_relation(reached: &Reached) -> Option<(usize, &Relation)> {
    match &reached.thing {
        Thing::Relation(relation) if relation.is_named => Some((reached.place?, relation)),
        Thing::Relation(_) | Thing::Function(_) | Thing::RowLock | Thing::Type => None,
    }
}

fn existing(settings: &Settings, relation: &Relation) -> ObjectRef {
    ObjectRef {
        kind: relation.kind.into(),
        path: vec![
            settings.database.clone(),
            relation.schema.clone(),
            relation.name.clone(),
        ],
    }
}

/// A name the server does not know, which a `create table` would add to the first schema.
fn new_table(settings: &Settings, name: &Name) -> Option<ObjectRef> {
    let schema = name.schema.as_ref().or(settings.schema.as_ref())?;
    Some(ObjectRef {
        kind: ObjectKind::Table,
        path: vec![settings.database.clone(), schema.clone(), name.name.clone()],
    })
}
