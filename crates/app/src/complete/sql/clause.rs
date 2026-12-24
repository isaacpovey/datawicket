//! What fits at each place in a query, from the words in front of it.

use std::ops::Range;

use super::{query::Reader, scan::Kind};

/// Words that can change the clause.
const CLAUSES: &[&str] = &[
    "as",
    "by",
    "column",
    "conflict",
    "from",
    "having",
    "into",
    "join",
    "limit",
    "offset",
    "on",
    "references",
    "returning",
    "select",
    "set",
    "table",
    "truncate",
    "update",
    "using",
    "values",
    "when",
    "where",
];

/// What the last word that says so asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clause {
    Start,
    Table,
    /// Right behind a table and its alias.
    AfterTable,
    /// A name that nobody has used yet.
    NewName,
    SelectList,
    JoinCondition,
    SharedColumns,
    Condition,
    /// `group by`, `order by`
    List,
    Set,
    /// `limit`, `offset`
    Count,
    Values,
}

#[derive(Clone, Copy)]
pub struct AtPlace {
    pub clause: Clause,
    /// Where the part of `from` between two commas starts, which is all that a join in it sees.
    pub joined_from: usize,
}

impl Reader<'_> {
    pub(super) fn next(&self, (start, position): (usize, usize), before: AtPlace) -> AtPlace {
        let clause = self.next_clause((start, position), before.clause);
        let goes_on = before.clause == Clause::Table
            || self.is(position, &["join"])
            || self.is(start, &["merge"]);
        let starts_anew = clause == Clause::Table && !goes_on;
        AtPlace {
            clause,
            joined_from: if starts_anew {
                position
            } else {
                before.joined_from
            },
        }
    }

    fn next_clause(&self, (start, position): (usize, usize), clause: Clause) -> Clause {
        let clause = if clause == Clause::NewName {
            Clause::SelectList
        } else {
            clause
        };
        if self.statement.is(position, Kind::Comma) {
            return match clause {
                Clause::AfterTable | Clause::JoinCondition | Clause::SharedColumns => Clause::Table,
                Clause::Start
                | Clause::Table
                | Clause::NewName
                | Clause::SelectList
                | Clause::Condition
                | Clause::List
                | Clause::Set
                | Clause::Count
                | Clause::Values => clause,
            };
        }
        let Some(word) = self.statement.one_of(position, CLAUSES) else {
            return clause;
        };
        let changes = || self.is(start, &["delete", "merge"]);
        match word {
            "select" | "returning" => Clause::SelectList,
            "from" if self.follows(position, &["distinct"]) && self.is_comparison(position) => {
                clause
            }
            "from" | "join" | "into" | "references" | "truncate" => Clause::Table,
            "update" if self.follows(position, &["for", "do", "then", "key", "on", "or"]) => clause,
            "update" => Clause::Table,
            "table" if self.follows(position, &["create"]) => Clause::NewName,
            "table" => Clause::Table,
            "using" if changes() => Clause::Table,
            "using" => Clause::SharedColumns,
            "on" if self.is(start, &["create"]) => Clause::Table,
            "on" => Clause::JoinCondition,
            "where" | "having" | "when" | "conflict" => Clause::Condition,
            "by" => Clause::List,
            "column" if self.follows(position, &["add"]) => Clause::NewName,
            "set" | "column" => Clause::Set,
            "limit" | "offset" => Clause::Count,
            "as" if clause == Clause::SelectList => Clause::NewName,
            "values" => Clause::Values,
            _ => clause,
        }
    }

    /// `is distinct from` compares, and `select distinct from` is not finished yet.
    fn is_comparison(&self, from: usize) -> bool {
        from.checked_sub(2)
            .is_some_and(|before| self.is(before, &["is", "not"]))
    }

    pub(super) fn clause_in_table(&self, table: Range<usize>, place: usize) -> Option<Clause> {
        match self.follows(place, &["as"]) {
            _ if !table.contains(&place) => None,
            true => Some(Clause::NewName),
            false => Some(Clause::AfterTable),
        }
    }
}
