use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use datawicket_core::catalog::{ObjectRef, Relation};
use datawicket_postgres::{written_name, written_text};

use super::{
    catalog::{Function, Table},
    clause::Clause,
    keywords,
    offer::{
        Offer, SubjectOf, Writes, bare_columns, offer, offer_column, offer_function,
        offer_keywords, offer_table,
    },
    query::{Column, Declared, Reader, Scope, Source, columns_of},
    scan::Kind,
    statement::Statement,
    word::WordAtCursor,
};
use crate::complete::SuggestionKind;

/// Operators with a label of an enum on the other side.
const COMPARISONS: &[&str] = &["=", "<>", "!="];

pub struct Place<'a, 'b> {
    reader: &'b Reader<'a>,
    word: &'b WordAtCursor,
    /// `o` in `o.status`.
    path: Vec<Cow<'a, str>>,
    /// The token at which the path starts, or else the word.
    start: usize,
    scope: Scope<'a>,
}

impl<'a, 'b> Place<'a, 'b> {
    pub fn find(reader: &'b Reader<'a>, word: &'b WordAtCursor) -> Self {
        let (path, start) = path_before(reader.statement, word.position);
        Self {
            scope: reader.scope(start),
            reader,
            word,
            path,
            start,
        }
    }

    pub fn offers(&self) -> Vec<Offer<'a>> {
        let statement = self.reader.statement;
        let before = self.start.checked_sub(1);
        if self.word.is_text {
            return self.labels();
        }
        if self.word.position != self.start {
            return self.qualified();
        }
        // The name in front of the dot is missing.
        if before.is_some_and(|before| statement.is(before, Kind::Dot)) {
            return vec![];
        }
        if let Some(before) = before
            && statement.is(before, Kind::Word)
        {
            if statement.one_of(before, &["as"]).is_some() {
                return vec![];
            }
            if let Some(next) = keywords::after_word(statement.source(before)) {
                return offer_keywords(&[next]);
            }
        }
        match self.scope.group {
            Some(opened) => self.in_group(opened),
            None => self.in_query(),
        }
    }

    fn in_query(&self) -> Vec<Offer<'a>> {
        match self.scope.clause {
            Clause::Start if self.is_first() => offer_keywords(&[keywords::STATEMENTS]),
            Clause::Table => self.tables(),
            Clause::NewName => vec![],
            // More likely an alias than a word
            Clause::AfterTable if self.word.typed.chars().count() == 1 => vec![],
            Clause::Count if !self.is_after_value() => vec![],
            Clause::Set if self.is_after(&["set", "column"], Kind::Comma) => self.changed_columns(),
            clause if self.is_after_value() => offer_keywords(&keywords::after(clause)),
            Clause::JoinCondition if self.is_after(&["on"], Kind::Open) => {
                let conditions = self.join_conditions();
                conditions.into_iter().chain(self.values()).collect()
            }
            Clause::Start
            | Clause::AfterTable
            | Clause::SelectList
            | Clause::JoinCondition
            | Clause::SharedColumns
            | Clause::Condition
            | Clause::List
            | Clause::Set
            | Clause::Count
            | Clause::Values => self.values(),
        }
    }

    fn in_group(&self, opened: usize) -> Vec<Offer<'a>> {
        let statement = self.reader.statement;
        let innermost = self.scope.levels.first();
        let sources = innermost.map_or(&[][..], Vec::as_slice);
        let before = opened.checked_sub(1);
        let word = before.and_then(|it| statement.one_of(it, &["using", "conflict", "as"]));
        let target = sources
            .iter()
            .find(|it| it.end == opened && it.table.is_some());
        match (word, target) {
            (Some("using"), _) => self.shared_columns(sources),
            (Some("conflict"), _) => sources.first().map_or_else(Vec::new, bare_columns),
            (Some(_), _) if self.is_first() => offer_keywords(&[keywords::STATEMENTS]),
            (_, Some(target)) => bare_columns(target),
            _ if self.is_after_value() => offer_keywords(&keywords::after(Clause::Condition)),
            _ if self.scope.clause == Clause::Values => {
                let values = self.values();
                let is_column = |offer: &Offer<'_>| offer.kind == SuggestionKind::Column;
                values.into_iter().filter(|it| !is_column(it)).collect()
            }
            _ => self.values(),
        }
    }

    fn is_first(&self) -> bool {
        self.start
            .checked_sub(1)
            .is_none_or(|before| self.reader.statement.is(before, Kind::Open))
    }

    fn is_after(&self, words: &[&'static str], kind: Kind) -> bool {
        self.start.checked_sub(1).is_some_and(|before| {
            let statement = self.reader.statement;
            statement.one_of(before, words).is_some() || statement.is(before, kind)
        })
    }

    fn is_after_value(&self) -> bool {
        self.start.checked_sub(1).is_some_and(|before| {
            !self.reader.statement.is(before, Kind::Open) && self.reader.ends_value(before)
        })
    }

    fn sources(&self) -> impl Iterator<Item = &Source<'a>> {
        self.scope.levels.iter().flatten()
    }

    fn values(&self) -> Vec<Offer<'a>> {
        let functions = self.reader.catalog.functions.iter().map(offer_function);
        let mut offers = self.labels();
        offers.extend(self.columns());
        let mut names = HashSet::new();
        offers.extend(self.sources().filter_map(|source| {
            let name = source.name.clone()?;
            if !names.insert(name.clone()) {
                return None;
            }
            Some(Offer {
                detail: source.table.map_or("", Table::name).into(),
                writes: Writes::Names(vec![name.clone()]),
                subject: source.table.map(SubjectOf::Table),
                ..offer(SuggestionKind::Table, name)
            })
        }));
        offers.extend(functions);
        offers.extend(offer_keywords(&[keywords::VALUES]));
        offers
    }

    /// A name that is in two tables, or in a query further in, needs its table in front.
    fn columns(&self) -> Vec<Offer<'a>> {
        let mut seen = HashMap::<&str, usize>::new();
        let mut hidden = HashSet::<&str>::new();
        let mut offers = Vec::new();
        for level in &self.scope.levels {
            let mut here = HashMap::<&str, usize>::new();
            for column in level.iter().flat_map(|source| source.columns.iter()) {
                *here.entry(&column.name).or_default() += 1;
            }
            let is_clear = |column: &Column<'_>| {
                here.get(&*column.name) == Some(&1) && !seen.contains_key(&*column.name)
            };
            for source in level {
                let name = source.name.as_deref();
                let is_hidden = name.is_some_and(|name| hidden.contains(name));
                let needed = |column: &_| source.name.as_ref().filter(|_| !is_clear(column));
                let columns = source.columns.iter();
                let columns = columns.filter(|column| !is_hidden || is_clear(column));
                offers.extend(columns.map(|column| offer_column(column, needed(column))));
            }
            seen.extend(here);
            hidden.extend(level.iter().filter_map(|source| source.name.as_deref()));
        }
        offers
    }

    /// After `o.`
    fn qualified(&self) -> Vec<Offer<'a>> {
        let catalog = self.reader.catalog;
        let in_schema = || match self.path.last() {
            Some(schema) => catalog
                .tables
                .iter()
                .filter(|table| table.schema() == Some(schema))
                .map(|table| offer_table(table, 1))
                .collect(),
            None => vec![],
        };
        if self.scope.clause == Clause::Table && self.scope.group.is_none() {
            return in_schema();
        }
        let source = match self.path.as_slice() {
            [name] => self.scope.source(name),
            _ => None,
        };
        let columns = match (source, catalog.find(&self.path)) {
            (Some(source), _) => source.columns.clone(),
            (None, Some(table)) if self.is_out_of_reach(table) => return vec![],
            (None, Some(table)) => columns_of(table),
            (None, None) => return in_schema(),
        };
        columns.iter().map(|it| offer_column(it, None)).collect()
    }

    /// Whether the statement has the table, but not under this name or not for this place.
    fn is_out_of_reach(&self, table: &Table) -> bool {
        let is_it = |it: &Table| it.object.object == table.object.object;
        let name = Some(table.name());
        let out_of_reach = || self.scope.out_of_reach.iter();
        let is_named = self
            .sources()
            .any(|it| it.name.as_deref() == name && it.table.is_some_and(is_it));
        let is_there = self
            .sources()
            .chain(out_of_reach())
            .any(|it| it.tables().any(is_it));
        let is_taken = self.path.len() == 1 && out_of_reach().any(|it| it.name.as_deref() == name);
        !is_named && (is_there || is_taken)
    }

    fn tables(&self) -> Vec<Offer<'a>> {
        let statement = self.reader.statement;
        let catalog = self.reader.catalog;
        let with = self.scope.with.iter().map(|with| Offer {
            detail: "with".into(),
            writes: Writes::Names(vec![with.name.clone()]),
            ..offer(SuggestionKind::Table, with.name.clone())
        });
        let taken: HashSet<_> = self.scope.with.iter().map(|with| &*with.name).collect();
        let tables = catalog.tables.iter().map(|table| match &*table.names {
            [name] if taken.contains(name.as_str()) => offer_table(table, 2),
            names => offer_table(table, names.len()),
        });
        let reads = ["from", "join", "lateral"];
        let is_read = |before: usize| {
            statement.one_of(before, &reads).is_some()
                || statement.is(before, Kind::Comma)
                || statement.is(before, Kind::Open)
        };
        let returns_rows = |function: &&Function| {
            let signatures = &function.signatures;
            signatures
                .iter()
                .any(|it| it.returns.starts_with("SETOF") || it.returns.starts_with("TABLE"))
        };
        let is_read = self.start.checked_sub(1).is_some_and(is_read);
        let functions = catalog
            .functions
            .iter()
            .filter(|_| is_read)
            .filter(returns_rows);
        with.chain(tables)
            .chain(functions.map(offer_function))
            .chain(offer_keywords(&[keywords::TABLES]))
            .collect()
    }

    /// `update … set` only takes names of the table it changes.
    fn changed_columns(&self) -> Vec<Offer<'a>> {
        let changed = self.scope.levels.first().and_then(|level| level.first());
        changed.map_or_else(Vec::new, bare_columns)
    }

    fn shared_columns(&self, sources: &[Source<'a>]) -> Vec<Offer<'a>> {
        let Some((joined, others)) = sources.split_last() else {
            return vec![];
        };
        let is_shared =
            |column: &&Column<'_>| others.iter().any(|it| it.column(&column.name).is_some());
        let shared = joined.columns.iter().filter(is_shared);
        shared.map(|column| offer_column(column, None)).collect()
    }

    /// After `join customers c on`, from the foreign keys between it and the tables before it.
    fn join_conditions(&self) -> Vec<Offer<'a>> {
        let level = self.scope.levels.first();
        let Some((joined, others)) = level.and_then(|level| level.split_last()) else {
            return vec![];
        };
        let pairs = others
            .iter()
            .rev()
            .flat_map(|other| [(joined, other), (other, joined)]);
        let conditions = pairs.flat_map(|(from, to)| {
            let relations = self.reader.catalog.relations.iter();
            relations.filter_map(move |relation| join_condition(relation, (from, to)))
        });
        conditions
            .map(|condition| Offer {
                detail: "foreign key".into(),
                ..offer(SuggestionKind::Answer, condition)
            })
            .collect()
    }

    /// Of the enum on the other side of the comparison.
    fn labels(&self) -> Vec<Offer<'a>> {
        let Some(column) = self.compared().and_then(|end| self.column_ending(end)) else {
            return vec![];
        };
        let labels = column.field.allowed_values.iter();
        labels
            .filter_map(|label| written_text(label))
            .map(|label| Offer {
                name: label.find('\'').map_or(0, |quote| quote + 1),
                subject: Some(SubjectOf::Column(column)),
                ..offer(SuggestionKind::Answer, label)
            })
            .collect()
    }

    /// The last token of what the value here is compared with.
    fn compared(&self) -> Option<usize> {
        let statement = self.reader.statement;
        let before = self.start.checked_sub(1)?;
        if COMPARISONS.contains(&statement.source(before)) {
            return before.checked_sub(1);
        }
        let opened = self.scope.group?;
        let is_in_list = statement.is(before, Kind::Comma) || before == opened;
        let is_in = opened.checked_sub(1)?;
        if !is_in_list || statement.one_of(is_in, &["in"]).is_none() {
            return None;
        }
        let compared = is_in.checked_sub(1)?;
        match statement.one_of(compared, &["not"]) {
            Some(_) => compared.checked_sub(1),
            None => Some(compared),
        }
    }

    fn column_ending(&self, end: usize) -> Option<Declared<'a>> {
        let statement = self.reader.statement;
        let name = statement.name(end)?;
        let (path, _) = path_before(statement, end);
        self.scope.column(&path, &name)?.from
    }
}

/// `["o"]` in front of `status` in `o.status`, and the token at which it starts.
pub fn path_before<'a>(statement: &Statement<'a>, position: usize) -> (Vec<Cow<'a, str>>, usize) {
    let mut start = position;
    let mut path = Vec::new();
    while let Some(before) = start.checked_sub(2)
        && statement.is(before + 1, Kind::Dot)
        && let Some(name) = statement.name(before)
    {
        path.push(name);
        start = before;
    }
    path.reverse();
    (path, start)
}

fn join_condition<'a>(
    relation: &Relation,
    (from, to): (&Source<'a>, &Source<'a>),
) -> Option<String> {
    let is = |source: &Source<'_>, path: &[String]| {
        source
            .table
            .is_some_and(|table| table.object.object.path == path)
    };
    if !is(from, &relation.from.path) || !is(to, &relation.to.path) {
        return None;
    }
    let pairs = relation.from_fields.iter().zip(&relation.to_fields);
    let parts: Option<Vec<_>> = pairs
        .map(|(one, other)| {
            Some(format!(
                "{} = {}",
                written_column(from, one)?,
                written_column(to, other)?
            ))
        })
        .collect();
    Some(parts?.join(" and "))
}

/// `o.customer_id`, by the name that the query gives the column.
fn written_column(source: &Source<'_>, declared: &str) -> Option<String> {
    let is_same = |column: &&Column<'_>| {
        let from = column.from.and_then(|from| from.field.path.last());
        from.is_some_and(|name| name == declared)
    };
    let column = source.columns.iter().find(is_same)?;
    let table = written_name(source.name.as_ref()?)?;
    Some(format!("{table}.{}", written_name(&column.name)?))
}

/// What comes before a condition on this table, to look for what fits in the condition. It is
/// never sent.
pub fn condition_lead(object: &ObjectRef) -> Option<String> {
    // With its schema, but without the database, which is always the one that is open.
    let from = object.path.len().saturating_sub(2);
    let names = object.path[from..].iter().map(|name| written_name(name));
    let table = names.collect::<Option<Vec<_>>>()?.join(".");
    Some(format!("select * from {table} where "))
}
