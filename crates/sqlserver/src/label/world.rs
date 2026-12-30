use std::collections::{BTreeSet, HashMap};

use datawicket_core::catalog::{ObjectKind, ObjectRef};

use super::{
    scan::{EXECUTE_AS, Finding, Scan, Scanner},
    words::{SYSTEM_ONLY_READ, is_in},
};
use crate::sql::{Name, NameReader, tokens};

/// What names stand for, as the server says.
#[derive(Debug, Default)]
pub(crate) struct World {
    pub database: String,
    pub schema: String,
    /// Also the names that nothing was found for.
    pub known: HashMap<Name, Option<Found>>,
    /// Of the definitions in `known`.
    pub bytes: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub sort: Sort,
    pub path: Vec<String>,
    /// How it was made. `None` when this user may not see that.
    pub definition: Option<String>,
    /// Triggers that would run when its rows change.
    pub has_triggers: bool,
    /// Rows of other tables would change with its own.
    pub has_cascades: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sort {
    Table,
    View,
    /// Written in T-SQL.
    Function,
    Synonym(String),
    /// Such as a function from an assembly.
    Other,
}

/// How sure it is that a name only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Certainty {
    OnlyReads,
    /// Most likely, but nobody could look.
    Unclear,
    MayDoAnything,
}

/// What reading some names does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Effects {
    pub certainty: Certainty,
    /// Keeps others waiting until the transaction ends, or takes a number from a sequence.
    pub changes: bool,
}

impl Effects {
    const fn of(certainty: Certainty) -> Self {
        Self {
            certainty,
            changes: false,
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            certainty: self.certainty.max(other.certainty),
            changes: self.changes || other.changes,
        }
    }
}

/// How a statement uses a name. Only a function can be called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Read,
    Call,
}

impl World {
    pub(super) fn found(&self, name: &Name) -> Option<&Found> {
        self.known.get(name).and_then(Option::as_ref)
    }

    /// Follows a synonym to what it stands for.
    fn resolved(&self, name: &Name) -> Option<&Found> {
        let found = self.found(name)?;
        match &found.sort {
            Sort::Synonym(_) => self.found(&found.stands_for()?),
            Sort::Table | Sort::View | Sort::Function | Sort::Other => Some(found),
        }
    }

    /// Something that is not there is taken for a table.
    pub(super) fn object(&self, name: &Name) -> ObjectRef {
        let unresolved = || {
            let database = name.database.as_ref().unwrap_or(&self.database);
            let schema = name.schema.as_ref().unwrap_or(&self.schema);
            let server = name.server.iter().cloned();
            let path = [database, schema, &name.name].map(Clone::clone);
            (ObjectKind::Table, server.chain(path).collect())
        };
        let (kind, path) = self.resolved(name).map_or_else(unresolved, |found| {
            (found.sort.object_kind(), found.path.clone())
        });
        ObjectRef { kind, path }
    }

    pub(super) fn is_table_or_view(&self, name: &Name) -> bool {
        let found = self.resolved(name);
        found.is_some_and(|found| matches!(found.sort, Sort::Table | Sort::View))
    }

    /// Whether this verb changes something besides the table too.
    pub(super) fn has_side_effects(&self, name: &Name, verb: &str) -> bool {
        if name.is_temporary() {
            return false;
        }
        name.server.is_some()
            || self.resolved(name).is_none_or(|found| {
                found.sort != Sort::Table
                    || found.has_triggers
                    || (found.has_cascades && verb != "insert")
            })
    }

    /// Also looks inside the views and functions that a statement uses, and inside the views that
    /// it changes.
    pub(super) fn effects(&self, (scan, changed): (&Scan, &[Name])) -> Effects {
        let mut functions = scan.functions.iter();
        if functions.any(|name| self.is_unknown_function((name, std::slice::from_ref(name)))) {
            return Effects::of(Certainty::MayDoAnything);
        }
        let mut seen = BTreeSet::new();
        let used = self.effects_of(scan, &mut seen);
        changed.iter().fold(used, |effects, name| {
            effects.and(self.effects_of_name((name, Use::Read), &mut seen))
        })
    }

    /// One that comes with the server, but that nobody here has heard of. Others need a schema,
    /// or are in one of these places.
    fn is_unknown_function(&self, (name, places): (&Name, &[Name])) -> bool {
        name.schema.is_none() && places.iter().all(|place| self.found(place).is_none())
    }

    fn effects_of(&self, scan: &Scan, seen: &mut BTreeSet<(Name, Use)>) -> Effects {
        let from_text = scan.findings.iter().map(|finding| finding.effects());
        let from_text = from_text.fold(Effects::of(Certainty::OnlyReads), Effects::and);
        let sources = scan.sources.iter().map(|name| (name, Use::Read));
        let functions = scan.functions.iter().map(|name| (name, Use::Call));
        sources.chain(functions).fold(from_text, |effects, used| {
            effects.and(self.effects_of_name(used, seen))
        })
    }

    fn effects_of_name(
        &self,
        (name, used): (&Name, Use),
        seen: &mut BTreeSet<(Name, Use)>,
    ) -> Effects {
        let is_function = used == Use::Call && !is_in(SYSTEM_ONLY_READ, &name.name);
        Effects::of(match self.known.get(name) {
            _ if name.is_temporary() || !seen.insert((name.clone(), used)) => Certainty::OnlyReads,
            // Through a synonym. A scan knows its own.
            _ if is_system(name) && is_function => Certainty::MayDoAnything,
            _ if is_system(name) => Certainty::OnlyReads,
            _ if name.server.is_some() => Certainty::Unclear,
            None => Certainty::MayDoAnything,
            // A query cannot use a table that is not there. With a schema, it can be a method of a
            // value.
            Some(None) if name.schema.is_some() => Certainty::Unclear,
            Some(None) => Certainty::OnlyReads,
            Some(Some(found)) => return self.effects_of_object((found, used), seen),
        })
    }

    fn effects_of_object(
        &self,
        (found, used): (&Found, Use),
        seen: &mut BTreeSet<(Name, Use)>,
    ) -> Effects {
        Effects::of(match (&found.sort, &found.definition) {
            (Sort::Table, _) => Certainty::OnlyReads,
            (Sort::Synonym(_), _) => match found.stands_for() {
                Some(base) => return self.effects_of_name((&base, used), seen),
                None => Certainty::MayDoAnything,
            },
            (Sort::View, None) => Certainty::Unclear,
            (Sort::View | Sort::Function, Some(_)) => return self.effects_of_module(found, seen),
            (Sort::Function, None) | (Sort::Other, _) => Certainty::MayDoAnything,
        })
    }

    fn effects_of_module(&self, found: &Found, seen: &mut BTreeSet<(Name, Use)>) -> Effects {
        let scan = found.scan();
        // The server lets a function change nothing but its own variables. It can only do more
        // through a procedure from outside the server, or on another server.
        let executes = scan
            .other_words
            .iter()
            .any(|word| word.starts_with("exec") && word != EXECUTE_AS);
        let mut functions = scan.functions.iter();
        let is_unknown = |name| self.is_unknown_function((name, &found.seen_from_here(name)));
        if executes || functions.any(is_unknown) {
            return Effects::of(Certainty::MayDoAnything);
        }
        let is_query = |name: &Name| {
            let places = found.seen_from_here(name);
            scan.maybe_not_there.contains(name)
                && places
                    .iter()
                    .all(|place| matches!(self.known.get(place), Some(None)))
        };
        let here = |names: &BTreeSet<Name>| {
            let names = names.iter().filter(|name| !is_query(name));
            names.flat_map(|name| self.used_by(found, name)).collect()
        };
        let scan = Scan {
            sources: here(&scan.sources),
            functions: here(&scan.functions),
            findings: scan.findings.clone(),
            ..Scan::default()
        };
        self.effects_of(&scan, seen)
    }

    /// Without the places after the first where nothing has the name.
    fn used_by(&self, module: &Found, name: &Name) -> Vec<Name> {
        let mut places = module.seen_from_here(name);
        let is_found = |name: &Name| self.found(name).is_some();
        if places.first().is_some_and(is_found) {
            places.retain(|name| self.known.get(name).is_none_or(Option::is_some));
        }
        places
    }
}

impl Finding {
    fn effects(self) -> Effects {
        match self {
            Self::Unknown | Self::ReachesOutside | Self::UnknownFunction => {
                Effects::of(Certainty::MayDoAnything)
            }
            Self::Method => Effects::of(Certainty::Unclear),
            Self::Locks | Self::TakesFromSequence => Effects {
                certainty: Certainty::OnlyReads,
                changes: true,
            },
        }
    }
}

impl Found {
    fn stands_for(&self) -> Option<Name> {
        let Sort::Synonym(base) = &self.sort else {
            return None;
        };
        let (name, _) = NameReader {
            source: base,
            tokens: &tokens(base),
        }
        .read()?;
        self.seen_from_here(&name).into_iter().next()
    }

    fn scan(&self) -> Scan {
        let source = self.definition.as_deref().unwrap_or_default();
        Scanner::scan((source, &tokens(source)))
    }

    /// Without a schema, the server looks in the one of the module and then in `dbo`.
    fn seen_from_here(&self, name: &Name) -> Vec<Name> {
        let [database, schema, _] = self.path.as_slice() else {
            return vec![];
        };
        if name.is_temporary() || name.server.is_some() {
            return vec![name.clone()];
        }
        let within = |schema: &str| Name {
            database: Some(name.database.as_ref().unwrap_or(database).clone()),
            schema: Some(schema.to_owned()),
            ..name.clone()
        };
        match &name.schema {
            Some(schema) => vec![within(schema)],
            None => vec![within(schema), within("dbo")],
        }
    }

    /// The names to look up next, to know what this does.
    pub(crate) fn uses(&self) -> BTreeSet<Name> {
        if let Some(base) = self.stands_for() {
            return BTreeSet::from([base]);
        }
        match self.sort {
            Sort::View | Sort::Function => {
                let scan = self.scan();
                let names = scan.sources.iter().chain(&scan.functions);
                names.flat_map(|name| self.seen_from_here(name)).collect()
            }
            Sort::Table | Sort::Synonym(_) | Sort::Other => BTreeSet::new(),
        }
    }
}

impl Sort {
    fn object_kind(&self) -> ObjectKind {
        match self {
            Self::View => ObjectKind::View,
            Self::Function | Self::Other => ObjectKind::Function,
            Self::Table | Self::Synonym(_) => ObjectKind::Table,
        }
    }
}

/// What comes with this server. Its tables and views only read, and so do the functions in
/// `SYSTEM_ONLY_READ`.
pub(crate) fn is_system(name: &Name) -> bool {
    let schema = name.schema.as_deref().unwrap_or_default();
    let is_schema = |system: &&str| schema.eq_ignore_ascii_case(system);
    name.server.is_none() && ["sys", "information_schema"].iter().any(is_schema)
}
