use std::collections::{BTreeSet, HashSet};

use datawicket_core::operation::{Risk, Trait};
use pg_query::{Node, NodeEnum, protobuf::RangeVar};

pub(crate) const LOCKS_ROWS: &str = "lock the rows it reads";

/// How a name is used, which decides what the server would look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// Read from.
    Relation,
    /// Rows in it change.
    Target(Action),
    /// Named by a statement such as `drop table`.
    Object,
    /// A `with` query hides the relation. It is looked up all the same, in case that is wrong.
    Shadowed,
    Function,
    /// Syntax in Postgres 18 that is an ordinary function name in older versions.
    KeywordFunction,
    /// The last part of `o.total`, which calls `total(o)` when `o` has no such column.
    Field,
    /// The same after an expression, as in `(1).total`. No table has a column that this could be.
    FieldOfValue,
    Operator,
    Type,
    Schema,
    Database,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Action {
    Insert,
    Update,
    Delete,
    Truncate,
}

impl Kind {
    /// The names `reached.sql` knows.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Relation => "relation",
            Self::Target(_) => "target",
            Self::Object => "object",
            Self::Shadowed => "shadowed",
            Self::Function => "function",
            Self::KeywordFunction => "keyword_function",
            Self::Field => "field",
            Self::FieldOfValue => "field_of_value",
            Self::Operator => "operator",
            Self::Type => "type",
            Self::Schema => "schema",
            Self::Database => "database",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Name {
    pub kind: Kind,
    pub schema: Option<String>,
    pub name: String,
}

/// Whether the server runs a statement or, under a plain `explain`, only plans it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Execution {
    Runs,
    OnlyPlanned,
}

/// What a statement finds when it is asked once more and nobody changed any data in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Answer {
    TheSame,
    /// It depends on something else, such as the time, a setting or the transaction.
    MayDiffer,
}

/// What the names in a later statement of the source stand for, once this one ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NamesAfter {
    TheSame,
    /// It ends a transaction or goes back in it, and so undoes a `set local`.
    TheSameOutsideTransaction,
    MayDiffer,
}

/// How many rows a value makes out of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Makes {
    OneRow,
    /// It calls something that returns a set.
    AnyNumber,
}

/// What can be said about a statement from its text alone.
#[derive(Debug)]
pub(crate) struct Contents {
    pub risk: Risk,
    pub traits: BTreeSet<Trait>,
    pub names: Vec<Name>,
    pub execution: Execution,
    pub answer: Answer,
    /// Where its kind says more than the traits.
    pub names_after: Option<NamesAfter>,
    pub sets_session: bool,
    seen: HashSet<Name>,
    /// What it does besides reading, in plain words.
    effects: Vec<String>,
    /// The `with` queries that can be named at this point of the walk.
    pub common_tables: Vec<String>,
    /// How many columns the walk has met, to tell `where true` from a filter.
    pub columns: usize,
}

impl Contents {
    pub(crate) fn new() -> Self {
        Self {
            risk: Risk::Read,
            traits: BTreeSet::new(),
            names: vec![],
            execution: Execution::Runs,
            answer: Answer::TheSame,
            names_after: None,
            sets_session: false,
            seen: HashSet::new(),
            effects: vec![],
            common_tables: vec![],
            columns: 0,
        }
    }

    pub(crate) fn not_understood() -> Self {
        let mut contents = Self::new();
        contents.add_unknown();
        contents.add_effect("run SQL that DataWicket cannot read".to_owned());
        contents
    }

    pub(crate) fn add_risk(&mut self, risk: Risk) {
        self.risk = self.risk.max(risk);
    }

    pub(crate) fn add_high(&mut self, reason: Trait) {
        self.add_risk(Risk::High);
        self.traits.insert(reason);
    }

    pub(crate) fn add_unknown(&mut self) {
        self.add_high(Trait::NotUnderstood);
    }

    pub(crate) fn names_after(&self) -> NamesAfter {
        let moves = [
            Trait::ChangesSchema,
            Trait::HiddenEffects,
            Trait::NotUnderstood,
        ];
        let sets = |it: &Name| it.kind == Kind::Function && it.name == "set_config";
        let may_differ =
            moves.iter().any(|it| self.traits.contains(it)) || self.names.iter().any(sets);
        self.names_after.unwrap_or(match may_differ {
            true => NamesAfter::MayDiffer,
            false => NamesAfter::TheSame,
        })
    }

    pub(crate) fn add_effect(&mut self, effect: String) {
        if !self.effects.contains(&effect) {
            self.effects.push(effect);
        }
    }

    pub(crate) fn add_name(&mut self, name: Name) {
        if self.seen.insert(name.clone()) {
            self.names.push(name);
        }
    }

    pub(crate) fn add_relation(&mut self, kind: Kind, relation: &RangeVar) {
        self.add_name(Name {
            kind,
            schema: (!relation.schemaname.is_empty()).then(|| relation.schemaname.clone()),
            name: relation.relname.clone(),
        });
    }

    /// Adds a name written as `name`, `schema.name` or `database.schema.name`.
    pub(crate) fn add_qualified(&mut self, kind: Kind, parts: &[Node]) {
        let texts: Option<Vec<_>> = parts.iter().map(text).collect();
        let (schema, name) = match texts.as_deref() {
            Some([name]) => (None, *name),
            Some([schema, name] | [_, schema, name]) => (Some((*schema).to_owned()), *name),
            _ => return self.add_unknown(),
        };
        self.add_name(Name {
            kind,
            schema,
            name: name.to_owned(),
        });
    }

    /// An operator the syntax implies, such as `=` in `join … using (id)`.
    pub(crate) fn add_implied_operators(&mut self, operators: &[&str]) {
        for operator in operators {
            self.add_name(Name {
                kind: Kind::Operator,
                schema: None,
                name: (*operator).to_owned(),
            });
        }
    }

    pub(crate) fn add_keyword_function(&mut self, name: &str) {
        self.add_name(Name {
            kind: Kind::KeywordFunction,
            schema: None,
            name: name.to_owned(),
        });
    }

    pub(crate) fn summary(&self) -> String {
        if !self.effects.is_empty() {
            return self.effects.join(", ");
        }
        let read: Vec<_> = self
            .names
            .iter()
            .filter(|name| name.kind == Kind::Relation)
            .map(|name| qualified((name.schema.as_deref(), &name.name)))
            .collect();
        match read.as_slice() {
            [] => "select".to_owned(),
            _ => format!("select from {}", read.join(", ")),
        }
    }

    pub(crate) fn explained(self) -> Self {
        let summary = format!("explain {}", self.summary());
        let not_understood = self.traits.contains(&Trait::NotUnderstood);
        Self {
            risk: if not_understood {
                Risk::High
            } else {
                Risk::Read
            },
            traits: self
                .traits
                .into_iter()
                .filter(|reason| *reason == Trait::NotUnderstood)
                .collect(),
            execution: Execution::OnlyPlanned,
            effects: vec![summary],
            ..self
        }
    }
}

pub(crate) fn text(node: &Node) -> Option<&str> {
    match &node.node {
        Some(NodeEnum::String(text)) => Some(&text.sval),
        _ => None,
    }
}

/// With its schema where the statement has one, because the same name can be in several.
fn qualified((schema, name): (Option<&str>, &str)) -> String {
    match schema {
        Some(schema) => format!("{}.{}", plain(schema), plain(name)),
        None => plain(name),
    }
}

pub(crate) fn name_of(relation: &RangeVar) -> String {
    let schema = &relation.schemaname;
    let schema = (!schema.is_empty()).then_some(schema.as_str());
    qualified((schema, &relation.relname))
}

/// Quotes anything that could pass for other words or hide some, such as a line break.
pub(crate) fn plain(name: &str) -> String {
    let is_plain = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if is_plain {
        name.to_owned()
    } else {
        format!("{name:?}")
    }
}
