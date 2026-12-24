//! What a statement says about the tables and columns at one place in it.

use std::{borrow::Cow, ops::Range, rc::Rc};

use datawicket_core::catalog::Field;

use super::{
    catalog::{Catalog, Table},
    clause::{AtPlace, Clause},
    scan::Kind,
    statement::Statement,
};
use crate::complete::Subject;

/// How many queries in each other are read, from the cursor outwards and inwards.
pub const DEEPEST: usize = 32;
/// Words that a query in parentheses starts with.
const QUERIES: &[&str] = &[
    "select", "with", "values", "insert", "update", "delete", "merge",
];
/// Words that can start another query on the same level.
const PARTS: &[&str] = &[
    "select",
    "insert",
    "update",
    "delete",
    "merge",
    "returning",
    "conflict",
];

#[derive(Clone)]
pub struct Column<'a> {
    pub name: Cow<'a, str>,
    pub from: Option<Declared<'a>>,
}

/// Where the catalog has a column.
#[derive(Clone, Copy)]
pub struct Declared<'a> {
    pub table: &'a Table,
    pub field: &'a Field,
}

impl Declared<'_> {
    pub fn subject(self) -> Subject {
        Subject::Column {
            table: self.table.object.object.clone(),
            name: self.field.path.concat(),
        }
    }
}

/// Something with columns that a query reads or changes.
#[derive(Clone)]
pub struct Source<'a> {
    /// What stands in front of its columns.
    pub name: Option<Cow<'a, str>>,
    pub table: Option<&'a Table>,
    /// Those that can no longer be named, because one alias stands for all of them.
    pub hides: Vec<&'a Table>,
    pub columns: Rc<[Column<'a>]>,
    /// The token after its name.
    pub end: usize,
}

impl<'a> Source<'a> {
    pub fn column(&self, name: &str) -> Option<&Column<'a>> {
        self.columns.iter().find(|column| column.name == name)
    }

    pub fn tables(&self) -> impl Iterator<Item = &'a Table> {
        self.table.into_iter().chain(self.hides.iter().copied())
    }
}

/// Everything known at one place.
pub struct Scope<'a> {
    pub clause: Clause,
    /// The parenthesis around the place, when what is inside is not a query of its own.
    pub group: Option<usize>,
    /// The innermost query first.
    pub levels: Vec<Vec<Source<'a>>>,
    /// In these queries, but not to be named at the place.
    pub out_of_reach: Vec<Source<'a>>,
    pub with: Vec<With<'a>>,
}

impl<'a> Scope<'a> {
    /// A table hides those further out that have the same name, also when it lacks the column.
    pub fn column(&self, path: &[Cow<'a, str>], name: &str) -> Option<&Column<'a>> {
        let Some(source) = path.last() else {
            return self
                .levels
                .iter()
                .find_map(|level| find_column(level, path, name));
        };
        self.source(source)?.column(name)
    }

    pub fn source(&self, name: &str) -> Option<&Source<'a>> {
        let mut sources = self.levels.iter().flatten();
        sources.find(|source| source.name.as_deref() == Some(name))
    }
}

#[derive(Clone)]
pub struct With<'a> {
    pub name: Cow<'a, str>,
    pub columns: Rc<[Column<'a>]>,
}

pub struct Query<'a> {
    at_place: AtPlace,
    pub sources: Vec<Source<'a>>,
}

/// The queries around the one that is read, and what `with` has named so far.
#[derive(Clone)]
pub struct Outer<'a> {
    pub with: Vec<With<'a>>,
    pub depth: usize,
}

/// The tokens that one query reads its tables from.
pub struct Part {
    pub tokens: Range<usize>,
    /// Where the clause is wanted. Can be past the end.
    pub place: usize,
    /// The clause it starts in.
    pub start: Clause,
}

/// What stands in one pair of parentheses, or the whole statement.
struct Level {
    tokens: Range<usize>,
    place: usize,
    opened: Option<usize>,
}

pub struct Reader<'a> {
    pub statement: &'a Statement<'a>,
    pub catalog: &'a Catalog,
}

impl<'a> Reader<'a> {
    /// In front of the token at this position.
    pub fn scope(&self, position: usize) -> Scope<'a> {
        let around = self.statement.around(position);
        let mut scope = Scope {
            clause: Clause::Start,
            group: None,
            levels: vec![],
            out_of_reach: vec![],
            with: vec![],
        };
        let opened = [None].into_iter().chain(around.iter().copied().map(Some));
        let places = around.iter().copied().chain([position]);
        let too_far_out = around.len().saturating_sub(DEEPEST);
        for (opened, place) in opened.zip(places).skip(too_far_out) {
            let tokens = match opened {
                Some(opened) => self.statement.content(opened),
                None => 0..self.statement.len(),
            };
            let level = Level {
                tokens,
                place,
                opened,
            };
            self.enter(level, &mut scope);
        }
        scope
    }

    fn enter(&self, level: Level, scope: &mut Scope<'a>) {
        let Level {
            tokens,
            place,
            opened,
        } = level;
        let is_table = matches!(scope.clause, Clause::Table | Clause::Start);
        let is_query = opened.is_none() || self.starts_query(&tokens);
        if opened.is_some() && !is_query && scope.clause != Clause::Table {
            scope.group = opened;
            return;
        }
        let sees_outside = !is_table
            || opened
                .and_then(|opened| opened.checked_sub(1))
                .is_some_and(|before| self.is(before, &["lateral"]));
        // It sees the queries further out, but not the tables next to it.
        if !sees_outside && !scope.levels.is_empty() {
            scope.levels.remove(0);
        }
        let start = match (is_query, scope.clause) {
            (false, clause) => clause,
            (true, _) => Clause::Start,
        };
        let mut outer = Outer {
            with: std::mem::take(&mut scope.with),
            depth: 0,
        };
        self.read_with((tokens.clone(), place), &mut outer);
        let part = Part {
            tokens: self.part(tokens, place),
            place,
            start,
        };
        let query = self.read(part, &outer);
        scope.with = outer.with;
        scope.clause = query.at_place.clause;
        scope.group = None;
        let (visible, others) = query.split_at(place);
        scope.levels.insert(0, visible);
        scope.out_of_reach.extend(others);
    }

    pub(super) fn is(&self, position: usize, words: &[&'static str]) -> bool {
        self.statement.one_of(position, words).is_some()
    }

    pub(super) fn follows(&self, position: usize, words: &[&'static str]) -> bool {
        position
            .checked_sub(1)
            .is_some_and(|before| self.is(before, words))
    }

    pub(super) fn starts_query(&self, level: &Range<usize>) -> bool {
        let first = level
            .clone()
            .find(|position| !self.statement.is(*position, Kind::Open));
        first.is_some_and(|first| self.is(first, QUERIES))
    }

    /// Where another query starts on the same level, such as after `union`.
    fn starts_part(&self, position: usize) -> bool {
        match self.statement.one_of(position, PARTS) {
            Some("select" | "returning" | "merge") => true,
            Some("conflict") => self.follows(position, &["on"]),
            Some(_) => !self.follows(position, &["for", "do", "then", "key", "on", "or"]),
            None => false,
        }
    }

    pub(super) fn part(&self, level: Range<usize>, place: usize) -> Range<usize> {
        let starts = self
            .statement
            .top_level(level.clone())
            .filter(|position| self.starts_part(*position));
        let (before, after): (Vec<_>, Vec<_>) = starts.partition(|start| *start < place);
        let start = before.last().copied().unwrap_or(level.start);
        let end = after.first().copied().unwrap_or(level.end);
        // These name the columns of the table that is changed.
        let goes_back = |start: usize| self.is(start, &["returning", "conflict"]);
        let is_change = |start: &&usize| !goes_back(**start) && !self.is(**start, &["select"]);
        match before.iter().rev().find(is_change) {
            Some(change) if goes_back(start) => *change..end,
            _ => start..end,
        }
    }

    /// Up to the query that holds the place, which can only name itself when it is recursive.
    pub(super) fn read_with(&self, (level, place): (Range<usize>, usize), outer: &mut Outer<'a>) {
        if !self.is(level.start, &["with"]) {
            return;
        }
        let is_recursive = self.is(level.start + 1, &["recursive"]);
        let mut position = level.start + if is_recursive { 2 } else { 1 };
        while let Some(name) = self.statement.name(position) {
            let named = position + 1;
            let content = self
                .statement
                .top_level(named..level.end)
                .skip_while(|it| !self.is(*it, &["as"]))
                .find(|it| self.statement.is(*it, Kind::Open));
            let Some(opened) = content else {
                return;
            };
            let content = self.statement.content(opened);
            // The place can be the parenthesis itself, seen from the level around it.
            let holds_place = opened <= place && place <= content.end;
            if place < opened || holds_place && !is_recursive {
                return;
            }
            let columns = self.outputs(content, outer);
            let columns = self.renamed(named, columns);
            outer.with.push(With { name, columns });
            position = self.statement.after(opened);
            if !self.statement.is(position, Kind::Comma) {
                return;
            }
            position += 1;
        }
    }

    /// The sources in one query, and its clause at the place.
    pub(super) fn read(&self, part: Part, outer: &Outer<'a>) -> Query<'a> {
        let Part { tokens, place, .. } = part;
        let mut sources = Vec::new();
        let mut at = AtPlace {
            clause: part.start,
            joined_from: tokens.start,
        };
        let mut at_place = None;
        let mut position = tokens.start;
        while position < tokens.end {
            if position >= place {
                at_place.get_or_insert(at);
            }
            if at.clause == Clause::Table && self.starts_table(position) {
                let end = self.table((position..tokens.end, &mut sources), outer);
                let inside = self.clause_in_table(position + 1..end, place);
                at_place = at_place.or(inside.map(|clause| AtPlace { clause, ..at }));
                at.clause = Clause::AfterTable;
                position = end;
            } else {
                at = self.next((tokens.start, position), at);
                position = self.statement.after(position);
            }
        }
        if self.is(tokens.start, &["insert"]) {
            // The others belong to the query that it takes its rows from.
            sources.truncate(1);
        }
        Query {
            at_place: at_place.unwrap_or(at),
            sources,
        }
    }
}

impl<'a> Query<'a> {
    /// What can be named at the place, and the others.
    fn split_at(self, place: usize) -> (Vec<Source<'a>>, Vec<Source<'a>>) {
        let AtPlace {
            clause,
            joined_from,
        } = self.at_place;
        let can_see = |source: &Source<'_>| match clause {
            Clause::Table | Clause::AfterTable => source.end <= place,
            Clause::JoinCondition | Clause::SharedColumns => {
                source.end <= place && source.end > joined_from
            }
            Clause::Start
            | Clause::NewName
            | Clause::SelectList
            | Clause::Condition
            | Clause::List
            | Clause::Set
            | Clause::Count
            | Clause::Values => true,
        };
        self.sources.into_iter().partition(can_see)
    }
}

impl Outer<'_> {
    pub fn deeper(&self) -> Self {
        Self {
            depth: self.depth + 1,
            ..self.clone()
        }
    }
}

/// `path` is what stands in front of the name.
pub fn find_column<'a, 'b>(
    sources: &'b [Source<'a>],
    path: &[Cow<'a, str>],
    name: &str,
) -> Option<&'b Column<'a>> {
    match path.last() {
        None => sources.iter().find_map(|source| source.column(name)),
        Some(source) => sources
            .iter()
            .find(|it| it.name.as_ref() == Some(source))?
            .column(name),
    }
}

pub fn columns_of(table: &Table) -> Rc<[Column<'_>]> {
    let fields = table.object.fields.iter();
    fields
        .filter_map(|field| {
            Some(Column {
                name: field.path.last()?.into(),
                from: Some(Declared { table, field }),
            })
        })
        .collect()
}
