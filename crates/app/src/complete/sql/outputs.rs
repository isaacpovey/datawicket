//! The columns that a query in another query returns.

use std::{ops::Range, rc::Rc};

use super::{
    clause::Clause,
    keywords,
    query::{Column, DEEPEST, Outer, Part, Reader, Source, find_column},
    scan::Kind,
};

/// A table cannot have more.
pub const MOST_COLUMNS: usize = 1_600;

/// Words that end a select list.
const AFTER_LIST: &[&str] = &[
    "from",
    "into",
    "where",
    "group",
    "having",
    "window",
    "union",
    "intersect",
    "except",
    "order",
    "limit",
    "offset",
    "fetch",
    "for",
    "returning",
    "select",
];

impl<'a> Reader<'a> {
    /// With the names in the parentheses here, if there are any.
    pub(super) fn renamed(&self, opened: usize, columns: Rc<[Column<'a>]>) -> Rc<[Column<'a>]> {
        if !self.statement.is(opened, Kind::Open) {
            return columns;
        }
        let names = self.split(self.statement.content(opened));
        let names: Vec<_> = names
            .into_iter()
            .filter_map(|item| self.statement.name(*item.first()?))
            .collect();
        let known = columns.iter().map(|column| column.from);
        let rest = columns.iter().skip(names.len()).cloned();
        let renamed = names.iter().zip(known.chain(std::iter::repeat(None)));
        renamed
            .map(|(name, from)| Column {
                name: name.clone(),
                from,
            })
            .chain(rest)
            .take(MOST_COLUMNS)
            .collect()
    }

    /// The tokens between the commas.
    fn split(&self, range: Range<usize>) -> Vec<Vec<usize>> {
        let mut items = vec![vec![]];
        for position in self.statement.top_level(range) {
            match items.last_mut() {
                Some(item) if !self.statement.is(position, Kind::Comma) => item.push(position),
                _ => items.push(vec![]),
            }
        }
        items
    }

    /// The columns that a query returns, as far as they have a name.
    pub(super) fn outputs(&self, level: Range<usize>, outer: &Outer<'a>) -> Rc<[Column<'a>]> {
        if outer.depth >= DEEPEST {
            return Rc::new([]);
        }
        if self.statement.is(level.start, Kind::Open) {
            return self.outputs(self.statement.content(level.start), &outer.deeper());
        }
        let mut inner = outer.deeper();
        self.read_with((level.clone(), usize::MAX), &mut inner);
        let first = |words: &[&'static str]| {
            self.statement
                .top_level(level.clone())
                .find(|position| self.is(*position, words))
        };
        if let Some(values) = first(&["values"])
            && first(&["select", "returning"]).is_none()
        {
            return self.numbered(values + 1);
        }
        let Some(list) = first(&["select"]).or_else(|| first(&["returning"])) else {
            return Rc::new([]);
        };
        let part = Part {
            tokens: self.part(level.clone(), list + 1),
            place: usize::MAX,
            start: Clause::Start,
        };
        let sources = self.read(part, &inner).sources;
        let end = self
            .statement
            .top_level(list + 1..level.end)
            .find(|position| self.is(*position, AFTER_LIST))
            .unwrap_or(level.end);
        let items = self.split(self.list_start(list)..end);
        items
            .iter()
            .flat_map(|item| self.output(item, &sources))
            .take(MOST_COLUMNS)
            .collect()
    }

    /// Past `distinct` and `distinct on (…)`.
    fn list_start(&self, list: usize) -> usize {
        let first = list + 1;
        if self.is(first, &["all"]) {
            return first + 1;
        }
        if !self.is(first, &["distinct"]) {
            return first;
        }
        match self.is(first + 1, &["on"]) && self.statement.is(first + 2, Kind::Open) {
            true => self.statement.after(first + 2),
            false => first + 1,
        }
    }

    /// `values (1, 2)` has `column1` and `column2`.
    fn numbered(&self, opened: usize) -> Rc<[Column<'a>]> {
        if !self.statement.is(opened, Kind::Open) {
            return Rc::new([]);
        }
        let count = self.split(self.statement.content(opened)).len();
        (1..=count.min(MOST_COLUMNS))
            .map(|number| Column {
                name: format!("column{number}").into(),
                from: None,
            })
            .collect()
    }

    fn output(&self, item: &[usize], sources: &[Source<'a>]) -> Vec<Column<'a>> {
        let (Some(first), Some(last)) = (item.first(), item.last()) else {
            return vec![];
        };
        if self.statement.source(*last) == "*" {
            return match item {
                [_] => sources.iter().flat_map(|it| it.columns.to_vec()).collect(),
                [.., name, dot, _] if self.statement.is(*dot, Kind::Dot) => {
                    let name = self.statement.name(*name);
                    let source = sources.iter().find(|source| source.name == name);
                    source.map_or_else(Vec::new, |source| source.columns.to_vec())
                }
                _ => vec![],
            };
        }
        let (path, end) = self.path(*first);
        let known = path
            .last()
            .and_then(|name| find_column(sources, &path[..path.len() - 1], name));
        // `total t`, `total as t`, or neither
        let alias = match item {
            [.., value, name]
                if *name >= end && (self.is(*value, &["as"]) || self.ends_value(*value)) =>
            {
                (!self.is(*name, &["end"]))
                    .then(|| self.statement.name(*name))
                    .flatten()
            }
            _ => None,
        };
        let is_only_path = item
            .get(end - first)
            .is_none_or(|next| alias.is_some() && *next + 2 > *last);
        let name = match alias {
            Some(alias) => Some(alias),
            None if self.is(*first, &["case"]) => Some("case".into()),
            None => path.last().cloned().filter(|_| {
                let next = item.get(end - first);
                next.is_none_or(|next| {
                    self.statement.is(*next, Kind::Open) && next == last
                        || self.statement.source(*next) == "::"
                })
            }),
        };
        let from = known
            .filter(|_| is_only_path)
            .and_then(|column| column.from);
        name.map(|name| Column { name, from }).into_iter().collect()
    }

    /// Whether a name after this token is an alias.
    pub fn ends_value(&self, position: usize) -> bool {
        let is_star = |it: &usize| self.statement.source(*it) == "*";
        // Every other star multiplies, so it stands between two values.
        let stars = (0..=position).rev().take_while(is_star).count();
        let follows_value = (position + 1)
            .checked_sub(stars + 1)
            .is_some_and(|before| self.ends_other_value(before));
        match stars {
            0 => follows_value,
            stars => follows_value == stars.is_multiple_of(2),
        }
    }

    fn ends_other_value(&self, position: usize) -> bool {
        match self.statement.token(position).map(|token| token.kind) {
            Some(Kind::Word) => !self.is(position, keywords::BEFORE_VALUE),
            // Where it closes is not among the tokens of its level.
            Some(
                Kind::QuotedName
                | Kind::Text
                | Kind::DollarText { .. }
                | Kind::Number
                | Kind::Open
                | Kind::Close,
            ) => true,
            Some(Kind::Operator | Kind::Comma | Kind::Dot | Kind::Semicolon | Kind::Comment)
            | None => false,
        }
    }
}
