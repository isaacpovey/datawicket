use std::ops::Range;

use super::{
    super::{reserved::may_start_a_query, words::is_other_case},
    Scanner,
};
use crate::sql::{Name, end_of_statement};

/// A name from `with a (b) as (…)`.
pub(super) struct MadeHere {
    name: String,
    /// The token that names it.
    pub defined_at: usize,
    /// The tokens among which the name stands for this. Before them it is something else.
    scope: Range<usize>,
    /// From here on, the statement may have ended.
    unclear_from: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    Same,
    /// Whether it is the same name depends on the database, for one with letters in another case,
    /// or on where the server ends the statement.
    Unclear,
}

impl Scanner<'_> {
    /// In a view or a function, a statement can start anywhere.
    pub(super) fn find_names_made_here(&mut self) {
        for at in 0..self.tokens.len() {
            if self.is(at, "with") {
                self.names_made_by(at);
            }
        }
    }

    /// `with a as (…), b (c) as (…)`
    fn names_made_by(&mut self, with: usize) {
        let mut made = vec![];
        let mut at = with;
        loop {
            let defined_at = at + 1;
            let Some((name, used)) = self.name_at(defined_at) else {
                break;
            };
            at = defined_at + used;
            if self.is_symbol(at, '(') {
                at = self.after_parentheses(at);
            }
            if !self.is(at, "as") || !self.is_symbol(at + 1, '(') {
                break;
            }
            made.push((name.name, defined_at, at + 1));
            at = self.after_parentheses(at + 1);
            if !self.is_symbol(at, ',') {
                break;
            }
        }
        // Not without a name, because `with (nolock)` can be there many times.
        if made.is_empty() {
            return;
        }
        let end = end_of_statement((self.source, self.tokens), with);
        let unclear_from = self.next_query((at, end));
        for (name, defined_at, start) in made {
            self.scan.queries.insert(name.clone());
            self.made_here.push(MadeHere {
                name,
                defined_at,
                scope: start..end,
                unclear_from,
            });
        }
    }

    /// `select 1 (select 2)` are two statements, but `isnull((select 1), 2)` is one. Where nobody
    /// can tell, this says that there is another one.
    fn next_query(&self, (start, end): (usize, usize)) -> usize {
        let mut depth = 0_usize;
        for at in start..end {
            if depth == 0 && at > start && may_start_a_query((self.source, self.tokens), at) {
                return at;
            }
            if self.is_symbol(at, '(') {
                depth += 1;
            } else if self.is_symbol(at, ')') {
                depth = depth.saturating_sub(1);
            }
        }
        end
    }

    pub(super) fn made_here(&self, at: usize, name: &Name) -> Option<Spelling> {
        // `.orders` is never one of them.
        let can_be = name.is_plain() && !(at > 0 && self.is_symbol(at - 1, '.'));
        let here = self.made_here.iter();
        let mut here = here.filter(|made| can_be && made.scope.contains(&at));
        if here
            .clone()
            .any(|made| made.name == name.name && at < made.unclear_from)
        {
            return Some(Spelling::Same);
        }
        here.any(|made| made.name == name.name || is_other_case((&made.name, &name.name)))
            .then_some(Spelling::Unclear)
    }

    pub(super) fn after_parentheses(&self, start: usize) -> usize {
        let mut depth = 0_usize;
        for at in start..self.tokens.len() {
            if self.is_symbol(at, '(') {
                depth += 1;
            } else if self.is_symbol(at, ')') {
                depth = depth.saturating_sub(1);
            }
            if depth == 0 {
                return at + 1;
            }
        }
        self.tokens.len()
    }
}
