//! The tables that one query names, with their aliases.

use std::{borrow::Cow, ops::Range, rc::Rc};

use super::{
    catalog::Table,
    clause::Clause,
    outputs::MOST_COLUMNS,
    place::path_before,
    query::{Column, DEEPEST, Outer, Part, Reader, Source, columns_of},
    scan::Kind,
};

/// Words that cannot be the name of a table or its alias.
const RESERVED: &[&str] = &[
    "and",
    "as",
    "cross",
    "default",
    "except",
    "exists",
    "fetch",
    "for",
    "from",
    "full",
    "group",
    "having",
    "if",
    "inner",
    "intersect",
    "into",
    "join",
    "lateral",
    "left",
    "limit",
    "natural",
    "not",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "returning",
    "right",
    "select",
    "set",
    "tablesample",
    "union",
    "using",
    "values",
    "when",
    "where",
    "window",
    "with",
];

impl<'a> Reader<'a> {
    pub(super) fn starts_table(&self, position: usize) -> bool {
        self.statement.is(position, Kind::Open)
            || self.statement.name(position).is_some() && !self.is(position, RESERVED)
    }

    /// Adds what is named here, and returns where it ends.
    pub(super) fn table(
        &self,
        (rest, sources): (Range<usize>, &mut Vec<Source<'a>>),
        outer: &Outer<'a>,
    ) -> usize {
        let position = rest.start;
        if self.statement.is(position, Kind::Open) {
            let content = self.statement.content(position);
            let end = self.statement.after(position);
            let is_query = self.starts_query(&content);
            if !is_query && self.alias(end..rest.end).is_none() {
                sources.extend(self.joined(content, outer));
                return end;
            }
            let (columns, hides) = match is_query {
                true => (self.outputs(content, outer), vec![]),
                false => all_of(&self.joined(content, outer)),
            };
            let source = Source {
                name: None,
                table: None,
                hides,
                columns,
                end,
            };
            return self.add((source, end..rest.end), sources);
        }
        let (path, end) = self.path(position);
        let is_change = self.follows(position, &["into", "references", "on"]);
        let is_call = self.statement.is(end, Kind::Open) && !is_change;
        let with = match path.as_slice() {
            [name] => outer.with.iter().rev().find(|with| with.name == *name),
            _ => None,
        };
        let table = match with {
            None if !is_call => self.catalog.find(&path),
            _ => None,
        };
        let source = Source {
            name: path.last().cloned(),
            table,
            hides: vec![],
            columns: match (with, table) {
                (Some(with), _) => Rc::clone(&with.columns),
                (None, Some(table)) => columns_of(table),
                (None, None) => Rc::new([]),
            },
            end,
        };
        let after = if is_call {
            self.statement.after(end)
        } else {
            end
        };
        self.add((source, after..rest.end), sources)
    }

    /// The tables in `(orders o join stores s on …)`.
    fn joined(&self, content: Range<usize>, outer: &Outer<'a>) -> Vec<Source<'a>> {
        if outer.depth >= DEEPEST {
            return vec![];
        }
        let part = Part {
            tokens: content,
            place: usize::MAX,
            start: Clause::Table,
        };
        self.read(part, &outer.deeper()).sources
    }

    /// With the alias that may follow.
    fn add(
        &self,
        (source, rest): (Source<'a>, Range<usize>),
        sources: &mut Vec<Source<'a>>,
    ) -> usize {
        let end = rest.start;
        let Some((alias, after)) = self.alias(rest) else {
            sources.push(source);
            return end;
        };
        let (_, start) = path_before(self.statement, source.end - 1);
        // What follows in `insert into orders as o (…)` picks columns and does not rename them.
        let has_columns = self.statement.is(after, Kind::Open) && !self.follows(start, &["into"]);
        sources.push(Source {
            name: Some(alias),
            columns: match has_columns {
                true => self.renamed(after, source.columns),
                false => source.columns,
            },
            ..source
        });
        if has_columns {
            self.statement.after(after)
        } else {
            after
        }
    }

    fn alias(&self, rest: Range<usize>) -> Option<(Cow<'a, str>, usize)> {
        let position = match self.is(rest.start, &["as"]) {
            true => rest.start + 1,
            false => rest.start,
        };
        if position >= rest.end || self.is(position, RESERVED) {
            return None;
        }
        Some((self.statement.name(position)?, position + 1))
    }

    /// `orders`, `public.orders`, and where it ends.
    pub(super) fn path(&self, start: usize) -> (Vec<Cow<'a, str>>, usize) {
        let mut path: Vec<_> = self.statement.name(start).into_iter().collect();
        let mut end = start + 1;
        while self.statement.is(end, Kind::Dot)
            && let Some(name) = self.statement.name(end + 1)
        {
            path.push(name);
            end += 2;
        }
        (path, end)
    }
}

/// What an alias behind `(orders o join stores s on …)` stands for.
fn all_of<'a>(joined: &[Source<'a>]) -> (Rc<[Column<'a>]>, Vec<&'a Table>) {
    let columns = joined.iter().flat_map(|it| it.columns.iter());
    (
        columns.take(MOST_COLUMNS).cloned().collect(),
        joined.iter().flat_map(Source::tables).collect(),
    )
}
