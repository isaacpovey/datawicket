use std::ops::Range;

use crate::{
    label::{depends_on_the_moment, is_changing, is_reserved},
    sql::{Kind, Name, NameReader, Token, tokens},
};

/// How a statement can be shown before it runs.
pub(super) enum Shape<'a> {
    ChangedRows(ChangedRows<'a>),
    NewRows(NewRows<'a>),
}

/// An `update` or `delete` of one table, by a filter on that table.
pub(super) struct ChangedRows<'a> {
    pub target: Name,
    /// As the statement writes it.
    pub target_source: &'a str,
    pub filter: Option<&'a str>,
    /// Whether the filter gives another answer each time.
    pub is_changing: bool,
    /// Empty for a `delete`.
    pub assignments: Vec<(String, Cell<'a>)>,
}

/// `insert … values`
pub(super) struct NewRows<'a> {
    pub target: Name,
    /// Empty when the statement does not name them.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell<'a>>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Cell<'a> {
    Expression(&'a str),
    /// Can give another value each time.
    Changing(&'a str),
    /// Decided when the statement runs.
    Default,
}

struct Reader<'a> {
    source: &'a str,
    tokens: Vec<Token>,
}

impl<'a> Shape<'a> {
    /// `None` for every other statement.
    pub(super) fn of(source: &'a str) -> Option<Self> {
        let reader = Reader {
            source,
            tokens: tokens(source),
        };
        let is_temporary = |token: &Token| token.text(source).starts_with(['#', '@']);
        if reader.tokens.iter().any(is_temporary) {
            return None;
        }
        if reader.is(0, "insert") {
            return reader.new_rows().map(Self::NewRows);
        }
        reader.changed_rows().map(Self::ChangedRows)
    }
}

impl<'a> Reader<'a> {
    fn is(&self, at: usize, word: &str) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is(self.source, word))
    }

    fn is_symbol(&self, at: usize, symbol: char) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is_symbol(symbol))
    }

    fn name(&self, at: usize) -> Option<(Name, usize)> {
        NameReader {
            source: self.source,
            tokens: self.tokens.get(at..)?,
        }
        .read()
    }

    fn text(&self, tokens: Range<usize>) -> Option<&'a str> {
        let tokens = self.tokens.get(tokens)?;
        self.source
            .get(tokens.first()?.range.start..tokens.last()?.range.end)
    }

    /// When it can give another answer each time. Also when a function of the user's could, or a view in a part of the filter.
    fn depends_on_the_moment(&self, tokens: Range<usize>) -> bool {
        let is_call = |at: usize| {
            let word = self.tokens[at].text(self.source);
            let has_schema = at > 0 && self.is_symbol(at - 1, '.');
            self.is_symbol(at + 1, '(')
                && match self.tokens[at].kind {
                    Kind::Word if has_schema => true,
                    Kind::Word => !is_reserved(word) && depends_on_the_moment(word),
                    Kind::Quoted => true,
                    Kind::Variable
                    | Kind::Text
                    | Kind::Number
                    | Kind::Symbol(_)
                    | Kind::Unknown => false,
                }
        };
        let is_sampled = |at: usize| self.is(at, "tablesample");
        // What the server knows changes by itself.
        let is_of_the_server = |at: usize| {
            let schema = self.tokens[at].text(self.source);
            let schema = schema.trim_matches(['[', ']', '"']);
            self.is_symbol(at + 1, '.')
                && ["sys", "information_schema"]
                    .iter()
                    .any(|system| schema.eq_ignore_ascii_case(system))
        };
        let is_changing = |at: usize| {
            let token = &self.tokens[at];
            token.kind == Kind::Word && is_changing(token.text(self.source))
        };
        let mut tokens = tokens.into_iter();
        tokens.any(|at| is_changing(at) || is_call(at) || is_sampled(at) || is_of_the_server(at))
    }

    /// Where the token is that no parentheses are around, from `start` on.
    fn find(&self, start: usize, is_it: impl Fn(usize) -> bool) -> Option<usize> {
        let mut depth = 0_usize;
        for at in start..self.tokens.len() {
            if depth == 0 && is_it(at) {
                return Some(at);
            }
            if self.is_symbol(at, '(') {
                depth += 1;
            } else if self.is_symbol(at, ')') {
                depth = depth.checked_sub(1)?;
            }
        }
        None
    }

    fn changed_rows(&self) -> Option<ChangedRows<'a>> {
        let is_update = self.is(0, "update");
        if !is_update && !self.is(0, "delete") {
            return None;
        }
        let start = if self.is(1, "from") { 2 } else { 1 };
        let (target, used) = self.name(start)?;
        let after = start + used;
        let end = self.tokens.len();
        let filter = self.find(after, |at| self.is(at, "where"));
        let others = ["from", "output", "option", "with", "current"];
        let is_other = |at: usize| others.iter().any(|word| self.is(at, word));
        if self.find(after, is_other).is_some() {
            return None;
        }
        let head = after..filter.unwrap_or(end);
        let assignments = match is_update {
            true if self.is(after, "set") => self.assignments(after + 1..head.end)?,
            false if head.is_empty() => vec![],
            true | false => return None,
        };
        let filter = filter.map(|filter| filter + 1..end);
        Some(ChangedRows {
            target,
            target_source: self.text(start..after)?,
            is_changing: filter
                .clone()
                .is_some_and(|filter| self.depends_on_the_moment(filter)),
            filter: match filter {
                Some(filter) => Some(self.text(filter)?),
                None => None,
            },
            assignments,
        })
    }

    /// `None` for one such as `total += 1`.
    fn assignments(&self, tokens: Range<usize>) -> Option<Vec<(String, Cell<'a>)>> {
        let parts = self.parts(tokens)?.into_iter();
        let assignments = parts.map(|part| {
            let (column, used) = self.name(part.start)?;
            let value = part.start + used;
            let value = self.is_symbol(value, '=').then_some(value + 1..part.end)?;
            Some((column.name, self.cell(value)?))
        });
        assignments.collect()
    }

    fn cell(&self, tokens: Range<usize>) -> Option<Cell<'a>> {
        if self.is(tokens.start, "default") {
            return Some(Cell::Default);
        }
        let source = self.text(tokens.clone())?;
        Some(match self.depends_on_the_moment(tokens) {
            true => Cell::Changing(source),
            false => Cell::Expression(source),
        })
    }

    /// Between commas.
    fn parts(&self, tokens: Range<usize>) -> Option<Vec<Range<usize>>> {
        let mut parts = vec![];
        let mut start = tokens.start;
        while let Some(comma) = self
            .find(start, |at| self.is_symbol(at, ','))
            .filter(|comma| *comma < tokens.end)
        {
            parts.push(start..comma);
            start = comma + 1;
        }
        parts.push(start..tokens.end);
        let is_whole = parts.iter().all(|part| !part.is_empty());
        is_whole.then_some(parts)
    }

    /// What is between two parentheses, and what comes after them.
    fn inside(&self, start: usize) -> Option<(Range<usize>, usize)> {
        if !self.is_symbol(start, '(') {
            return None;
        }
        let end = self.find(start + 1, |at| self.is_symbol(at, ')'))?;
        Some((start + 1..end, end + 1))
    }

    fn new_rows(&self) -> Option<NewRows<'a>> {
        let start = if self.is(1, "into") { 2 } else { 1 };
        let (target, used) = self.name(start)?;
        let mut at = start + used;
        let mut columns = vec![];
        if let Some((names, after)) = self.inside(at) {
            for part in self.parts(names)? {
                let (name, used) = self.name(part.start)?;
                (used == part.len()).then_some(())?;
                columns.push(name.name);
            }
            at = after;
        }
        let mut rows = vec![];
        self.is(at, "values").then_some(())?;
        loop {
            let (values, after) = self.inside(at + 1)?;
            let cells = self.parts(values)?.into_iter();
            rows.push(cells.map(|cell| self.cell(cell)).collect::<Option<_>>()?);
            at = after;
            if !self.is_symbol(at, ',') {
                break;
            }
        }
        (at == self.tokens.len()).then_some(NewRows {
            target,
            columns,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_rows() {
        let source = "update dbo.orders set total = (1 + 2), note = default, [at] = getdate() \
                      where id in (1, 2) -- a";
        let Some(Shape::ChangedRows(changed)) = Shape::of(source) else {
            panic!("an update of one table");
        };
        assert_eq!(changed.target_source, "dbo.orders");
        assert_eq!(changed.filter, Some("id in (1, 2)"));
        assert!(!changed.is_changing);
        let expected = [
            ("total", Cell::Expression("(1 + 2)")),
            ("note", Cell::Default),
            ("at", Cell::Changing("getdate()")),
        ];
        let expected = expected.map(|(name, cell)| (name.to_owned(), cell));
        assert_eq!(changed.assignments, expected);
        let source = "update orders set total = dbo.len(note) where total < dbo.len(note)";
        let Some(Shape::ChangedRows(changed)) = Shape::of(source) else {
            panic!("an update of one table");
        };
        assert!(changed.is_changing);
        assert_eq!(changed.assignments[0].1, Cell::Changing("dbo.len(note)"));
        // A preview runs as another user after `execute as`.
        for user in ["user", "current_user", "session_user", "system_user"] {
            let source = format!("delete orders where note = {user}");
            let Some(Shape::ChangedRows(changed)) = Shape::of(&source) else {
                panic!("a delete from one table");
            };
            assert!(changed.is_changing, "{user}");
        }
    }

    #[test]
    fn new_rows() {
        let source = "insert into orders (id, note) values (1, 'a,b'), ((2), default)";
        let Some(Shape::NewRows(new)) = Shape::of(source) else {
            panic!("an insert of values");
        };
        assert_eq!(new.columns, ["id", "note"]);
        assert_eq!(
            new.rows,
            [
                [Cell::Expression("1"), Cell::Expression("'a,b'")],
                [Cell::Expression("(2)"), Cell::Default],
            ]
        );
    }

    #[test]
    fn what_cannot_be_shown() {
        for source in [
            "update o set total = 1 from orders o",
            "update top (1) orders set total = 1",
            "update orders set total += 1",
            "update orders set total = 1 output inserted.id",
            "update orders with (rowlock) set total = 1",
            "delete from orders where current of a",
            "delete #work where id = 1",
            "delete orders where id = @id",
            "insert into orders select * from customers",
            "insert into orders default values",
            "insert into orders (id) output inserted.id values (1)",
            "with a as (select 1 b) delete orders",
            "merge orders using customers on 1 = 1 when matched then delete;",
            "select 1",
        ] {
            assert!(Shape::of(source).is_none(), "{source}");
        }
    }
}
