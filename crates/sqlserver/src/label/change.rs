use std::{collections::BTreeSet, ops::Range};

use datawicket_core::operation::{Risk, Trait};

use super::{
    Parsed, Verdict,
    reserved::{is_reserved, may_start_a_query},
    words::{CHANGING, NOT_IN_A_READ, is_in, is_other_case},
    world::World,
};
use crate::sql::{Kind, Name, NameReader, Token};

/// The table that a statement changes, and the tokens that name it, with `into` or `from`.
pub(super) fn target((source, tokens): (&str, &[Token])) -> Option<(Name, Range<usize>)> {
    let is = |at: usize, word: &str| {
        let token = tokens.get(at);
        token.is_some_and(|token| token.is(source, word))
    };
    let verb = verb((source, tokens))?;
    let mut at = verb + 1;
    if is(at, "top") {
        while !tokens.get(at)?.is_symbol(')') {
            at += 1;
        }
        at += 1;
        at += usize::from(is(at, "percent"));
    }
    let start = at;
    if is(at, "into") || is(at, "from") {
        at += 1;
    }
    let first = tokens.get(at)?;
    if first.kind == Kind::Word && is_in(NOT_IN_A_READ, first.text(source)) {
        return None;
    }
    let (name, used) = NameReader {
        source,
        tokens: tokens.get(at..)?,
    }
    .read()?;
    let place = at..at + used;
    let is_called = tokens
        .get(place.end)
        .is_some_and(|token| token.is_symbol('('));
    // `update openquery(…)`. Only `insert` has names in parentheses here.
    let is_function = is_called && !is(verb, "insert") && !is_hint((source, tokens, place.end));
    let reaches_outside = is_in(super::words::REACH_OUTSIDE, &name.name);
    (!is_function && !reaches_outside).then_some((name, start..place.end))
}

/// `delete orders with (rowlock)` has `with`, so this is only the old way to write it.
fn is_hint((_, tokens, at): (&str, &[Token], usize)) -> bool {
    let is_word = tokens
        .get(at + 1)
        .is_some_and(|token| token.kind == Kind::Word);
    is_word && tokens.get(at + 2).is_some_and(|token| token.is_symbol(')'))
}

fn verb((source, tokens): (&str, &[Token])) -> Option<usize> {
    let changes = |token: &Token| {
        ["insert", "update", "delete", "merge"]
            .iter()
            .any(|verb| token.is(source, verb))
    };
    if !tokens.first()?.is(source, "with") {
        return changes(tokens.first()?).then_some(0);
    }
    let mut depth = 0_usize;
    for (at, token) in tokens.iter().enumerate() {
        if token.is_symbol('(') {
            depth += 1;
        } else if token.is_symbol(')') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && token.is(source, "select") {
            return None;
        } else if depth == 0 && changes(token) {
            return Some(at);
        }
    }
    None
}

impl Parsed<'_> {
    pub(super) fn change(&self, (verb, world): (&str, &World)) -> Verdict {
        let Some(target) = &self.target else {
            return self.not_a_table(verb);
        };
        if self.has_other_words(verb) {
            return self.script();
        }
        let Changed {
            mut tables,
            is_certain,
        } = self.changed((verb, target, world));
        let mut traits = BTreeSet::new();
        let has_side_effects = |table| world.has_side_effects(table, verb);
        let mut filled = self.scan.filled.iter();
        if !is_certain
            || tables.iter().any(has_side_effects)
            || filled.any(|table| world.has_side_effects(table, "insert"))
        {
            traits.insert(Trait::HiddenEffects);
        }
        let mut risk = Risk::Change;
        if verb != "insert" && !self.has_filter(verb) {
            risk = Risk::High;
            traits.insert(Trait::NoFilter);
        }
        let preposition = match verb {
            "insert" | "merge" => " into",
            "delete" => " from",
            _ => "",
        };
        let summary = tables.first().unwrap_or(target).shown();
        tables.extend(self.scan.filled.iter().cloned());
        self.with_effects((
            Verdict {
                summary: format!("{verb}{preposition} {summary}"),
                risk,
                traits,
                names: tables,
            },
            world,
        ))
    }

    /// Finds the table in `update o set … from orders o`.
    fn changed(&self, (verb, target, world): (&str, &Name, &World)) -> Changed {
        // The others change only what they name themselves.
        let has_aliases = target.is_plain() && matches!(verb, "update" | "delete");
        let aliases = || {
            let aliases = self.scan.aliases.iter();
            aliases.filter(|_| has_aliases)
        };
        if let Some((_, table)) = aliases().find(|(alias, _)| *alias == target.name) {
            return self.table_or_query((verb, table, world));
        }
        let mut similar = aliases().filter(|(alias, _)| is_other_case((alias, &target.name)));
        let Some((_, table)) = similar.next() else {
            return self.table_or_query((verb, target, world));
        };
        let mut changed = self.table_or_query((verb, table, world));
        // Only the server knows whether that is another name to this database.
        if world.found(target).is_some() {
            changed.tables.push(target.clone());
            changed.is_certain = false;
        }
        changed
    }

    fn table_or_query(&self, (verb, name, world): (&str, &Name, &World)) -> Changed {
        let in_from = self.scan.queries_in_from.iter();
        let in_from = in_from.filter(|_| matches!(verb, "update" | "delete"));
        let queries = self.scan.queries.iter().chain(in_from);
        let mut queries = queries.filter(|_| name.is_plain());
        let is_query = queries.clone().any(|query| *query == name.name);
        let may_be_query = queries.any(|query| is_other_case((query, &name.name)));
        let is_table = !is_query && (!may_be_query || world.found(name).is_some());
        Changed {
            tables: is_table.then(|| name.clone()).into_iter().collect(),
            is_certain: !is_query && !may_be_query,
        }
    }

    /// Such as `update statistics`, or a table on another server.
    fn not_a_table(&self, verb: &str) -> Verdict {
        match self.word(1).as_str() {
            "statistics" => Verdict::high("update statistics".to_owned(), &[]),
            _ => Verdict::high(
                format!("{verb} something that DataWicket cannot read"),
                &[Trait::NotUnderstood],
            ),
        }
    }

    /// Whether there is a keyword that this kind of change does not have.
    fn has_other_words(&self, verb: &str) -> bool {
        let expected: &[&str] = match verb {
            "insert" => &["insert", "into"],
            "update" => &["update", "set", "into"],
            "delete" => &["delete", "into"],
            _ => &["merge", "into", "insert", "update", "set", "delete"],
        };
        let mut words = self.scan.other_words.iter();
        words.any(|word| !expected.contains(&&**word))
    }

    fn has_filter(&self, verb: &str) -> bool {
        let filter = match verb {
            "merge" => self.merge_condition(),
            _ => self.clause(("where", "option")),
        };
        let mut others = (0..self.tokens.len()).filter(|at| {
            // `when not matched by source and o.id > 1 then`
            self.word(*at) == "by" && self.word(at + 1) == "source"
        });
        let is_filtered = |start: usize| {
            let end = (start..self.tokens.len()).find(|at| self.word(*at) == "then");
            self.names_a_column(start + 2..end.unwrap_or(start + 2))
        };
        filter.is_some_and(|filter| self.names_a_column(filter)) && others.all(is_filtered)
    }

    /// The joins of the source have an `on` too, but before it.
    fn merge_condition(&self) -> Option<Range<usize>> {
        let words = self.words_outside();
        let mut cases = 0_usize;
        let when = words.clone().find(|(_, word)| {
            match &**word {
                "case" => cases += 1,
                "end" => cases = cases.saturating_sub(1),
                _ => {}
            }
            cases == 0 && word == "when"
        });
        let when = when?.0;
        let on = words
            .filter(|(at, word)| *at < when && word == "on")
            .last()?;
        Some(on.0 + 1..when)
    }

    /// From one keyword to another one, outside of parentheses.
    fn clause(&self, (start, end): (&str, &str)) -> Option<Range<usize>> {
        let mut words = self.words_outside();
        let from = words.find(|(_, word)| word == start)?.0 + 1;
        let end = words.find(|(_, word)| word == end).map(|(at, _)| at);
        let end = end.unwrap_or(self.tokens.len());
        let next = (from..end).find(|at| self.is_next_query(*at));
        Some(from..next.unwrap_or(end))
    }

    /// Not `isnull((select 1), 2)`.
    fn is_next_query(&self, at: usize) -> bool {
        let is_call = self.tokens.get(at + 1).is_some_and(|it| it.is_symbol('('))
            && self.tokens[at - 1].kind != Kind::Symbol(')')
            && !is_reserved(self.tokens[at - 1].text(self.source));
        !is_call && may_start_a_query((self.source, &self.tokens), at)
    }

    /// The words that no parentheses are around, in lower case.
    fn words_outside(&self) -> impl Iterator<Item = (usize, String)> + Clone {
        let mut depth = 0_usize;
        let tokens = self.tokens.iter().enumerate();
        tokens.filter_map(move |(at, token)| {
            if token.is_symbol('(') {
                depth += 1;
            } else if token.is_symbol(')') {
                depth = depth.saturating_sub(1);
            }
            (depth == 0 && token.kind == Kind::Word).then(|| (at, self.word(at)))
        })
    }

    /// Also a collation, a time zone, and what is said about a value and not by a column.
    fn is_type_or_unit(&self, at: usize) -> bool {
        let Some(before) = at.checked_sub(1) else {
            return false;
        };
        let is_first = self.tokens[before].is_symbol('(')
            && before
                .checked_sub(1)
                .is_some_and(|function| is_in(FIRST_IS_NO_VALUE, &self.word(function)));
        // `cast(a as sys.int)`
        let is_part = self.tokens[before].is_symbol('.')
            && before
                .checked_sub(1)
                .is_some_and(|schema| self.is_type_or_unit(schema));
        // `geography::Point(…).Lat`, `trim(leading 'a' from 'ab')` and `at time zone 'UTC'`
        let next = self.tokens.get(at + 1);
        let is_static = next.is_some_and(|next| next.is_symbol(':'));
        let is_member = self.tokens[before].is_symbol('.')
            && before > 0
            && self.tokens[before - 1].is_symbol(')');
        let is_side = ["leading", "trailing", "both"].contains(&&*self.word(at))
            && next.is_some_and(|next| !matches!(next.kind, Kind::Symbol(_)));
        let zone = ["at", "time", "zone"];
        let in_zone = (0..3).any(|place| {
            let start = at.checked_sub(place);
            start.is_some_and(|start| (0..3).all(|it| self.word(start + it) == zone[it]))
        });
        let is_said = is_static || is_member || is_side || in_zone;
        is_said
            || is_first
            || is_part
            || matches!(&*self.word(before), "as" | "collate" | "national")
    }

    /// `where 1 = 1` leaves nothing out.
    fn names_a_column(&self, clause: Range<usize>) -> bool {
        clause.into_iter().any(|at| {
            let token = &self.tokens[at];
            let is_called = self
                .tokens
                .get(at + 1)
                .is_some_and(|next| next.is_symbol('('));
            match token.kind {
                Kind::Quoted => !is_called && !self.is_type_or_unit(at),
                Kind::Word => {
                    let word = token.text(self.source);
                    !is_called
                        && !self.is_type_or_unit(at)
                        && !is_reserved(word)
                        && !is_in(CHANGING, word)
                }
                Kind::Variable | Kind::Text | Kind::Number | Kind::Symbol(_) | Kind::Unknown => {
                    false
                }
            }
        })
    }
}

/// What a statement changes.
struct Changed {
    /// Empty for a query that the statement makes itself, which leads to a table or several.
    tables: Vec<Name>,
    is_certain: bool,
}

/// Functions whose first argument is no value, as in `convert(int, a)` and `datepart(year, a)`.
const FIRST_IS_NO_VALUE: &[&str] = &[
    "convert",
    "date_bucket",
    "dateadd",
    "datediff",
    "datediff_big",
    "datename",
    "datepart",
    "datetrunc",
    "try_convert",
];
