use std::ops::Range;

use super::lexer::{Kind, Token, tokens};

/// What is sent to the server in one go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Statement {
    pub range: Range<usize>,
    /// Of the whole source.
    pub tokens: Vec<Token>,
    /// Whether it is a batch, which can hold any number of statements.
    pub is_batch: bool,
}

/// Statements need nothing between them, so that is found out here. A batch where variables or
/// `if` and `while` tie the statements together is one of them.
///
/// Splitting in the wrong place is an error of the server's, not a wrong label: every piece is
/// labelled from its own text, and that is all that is sent.
pub(crate) fn statements(source: &str) -> Vec<Statement> {
    split(source, |batch| batch.pieces())
}

/// Where someone can pick one statement out of the source. One that asks about the statement
/// before it is still one of its own, because picking it must not run the one before.
pub(crate) fn places(source: &str) -> Vec<Range<usize>> {
    let statements = split(source, |batch| batch.statements()).into_iter();
    statements.map(|statement| statement.range).collect()
}

fn split(source: &str, read: for<'a> fn(&'a Batch<'a>) -> Vec<Statement>) -> Vec<Statement> {
    let tokens = tokens(source);
    let batches = tokens.split(|token| is_separator(source, token));
    batches
        .filter(|batch| !batch.is_empty())
        .flat_map(|batch| read(&Batch { source, batch }))
        .collect()
}

/// The token after the last one of the statement that starts with this one.
pub(crate) fn end_of_statement((source, batch): (&str, &[Token]), start: usize) -> usize {
    Batch { source, batch }.end(start)
}

/// `GO` on a line of its own. The server does not know it. The tools that send a script do.
fn is_separator(source: &str, token: &Token) -> bool {
    let (before, after) = (
        source.get(..token.range.start).unwrap_or_default(),
        source.get(token.range.end..).unwrap_or_default(),
    );
    let is_alone = |text: Option<&str>| text.is_none_or(|text| text.trim().is_empty());
    token.is(source, "go")
        && is_alone(before.rsplit(['\n', '\r']).next())
        && is_alone(after.split(['\n', '\r']).next())
}

struct Batch<'a> {
    source: &'a str,
    batch: &'a [Token],
}

/// Which keywords may still come in the statement that is being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    With,
    Select,
    Insert,
    Update,
    Merge,
    Simple,
    /// Runs until the next `;`.
    Whole,
}

impl Batch<'_> {
    fn pieces(&self) -> Vec<Statement> {
        let statements = self.statements();
        match statements.len() > 1 && self.looks_back() {
            true => vec![self.whole()],
            false => statements,
        }
    }

    /// Whether it asks about the statement before, which the server only knows within a batch.
    /// The questions that labels need would also come in between.
    fn looks_back(&self) -> bool {
        self.batch.iter().enumerate().any(|(at, token)| {
            let is_any = |words: &[&str]| {
                let text = token.text(self.source);
                words.iter().any(|word| text.eq_ignore_ascii_case(word))
            };
            let next = self.batch.get(at + 1);
            match token.kind {
                Kind::Variable => is_any(&["@@rowcount", "@@error"]),
                Kind::Word if next.is_some_and(|next| next.is_symbol('(')) => {
                    is_any(&["scope_identity", "rowcount_big"])
                }
                Kind::Word
                | Kind::Quoted
                | Kind::Text
                | Kind::Number
                | Kind::Symbol(_)
                | Kind::Unknown => false,
            }
        })
    }

    fn statements(&self) -> Vec<Statement> {
        let mut statements = vec![];
        let mut start = 0;
        while start < self.batch.len() {
            if self.batch[start].is_symbol(';') {
                start += 1;
                continue;
            }
            if self.ties_the_batch(start) {
                return vec![self.whole()];
            }
            let end = match self.is_module(start) {
                true => self.batch.len(),
                false => self.end(start),
            };
            statements.push(self.statement(start..end));
            start = end;
        }
        statements
    }

    fn whole(&self) -> Statement {
        Statement {
            is_batch: true,
            ..self.statement(0..self.batch.len())
        }
    }

    fn statement(&self, tokens: Range<usize>) -> Statement {
        let tokens = self.batch[tokens].to_vec();
        let start = tokens.first().map_or(0, |token| token.range.start);
        let end = tokens.last().map_or(0, |token| token.range.end);
        Statement {
            range: start..end,
            tokens,
            is_batch: false,
        }
    }

    fn is(&self, at: usize, word: &str) -> bool {
        self.batch
            .get(at)
            .is_some_and(|token| token.is(self.source, word))
    }

    fn is_any(&self, at: usize, words: &[&str]) -> bool {
        words.iter().any(|word| self.is(at, word))
    }

    fn ties_the_batch(&self, at: usize) -> bool {
        let is_block = self.is(at, "begin")
            && !self.is_any(at + 1, &["tran", "transaction", "distributed", "dialog"]);
        let is_label = self
            .batch
            .get(at + 1)
            .is_some_and(|token| token.is_symbol(':'));
        is_block || is_label || self.is_any(at, &["declare", "if", "while", "goto", "return"])
    }

    /// Its body is the rest of the batch.
    fn is_module(&self, at: usize) -> bool {
        let is_either = self.is(at, "create") && self.is(at + 1, "or");
        let kind = if is_either { at + 3 } else { at + 1 };
        self.is_any(at, &["create", "alter"])
            && self.is_any(kind, &["proc", "procedure", "function", "trigger", "view"])
    }

    fn verb(&self, at: usize) -> Verb {
        for (word, verb) in [
            ("with", Verb::With),
            ("select", Verb::Select),
            ("insert", Verb::Insert),
            ("update", Verb::Update),
            ("merge", Verb::Merge),
        ] {
            if self.is(at, word) {
                return verb;
            }
        }
        match self.batch[at].is_symbol('(') {
            true => Verb::Select,
            false if self.is_any(at, SIMPLE) => Verb::Simple,
            false => Verb::Whole,
        }
    }

    /// The token after the last one of the statement that starts here.
    fn end(&self, start: usize) -> usize {
        let mut verb = self.verb(start);
        let mut depth = 0_usize;
        for at in start..self.batch.len() {
            let token = &self.batch[at];
            // `with a as (…) (select …)`
            let follows = depth == 0 && at > start && self.batch[at - 1].is_symbol(')');
            if follows && verb == Verb::With && token.is_symbol('(') {
                verb = Verb::Select;
            }
            if token.is_symbol('(') {
                depth += 1;
            } else if token.is_symbol(')') {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && token.is_symbol(';') {
                // `merge` must end with one.
                return at + usize::from(verb == Verb::Merge);
            } else if depth == 0 && at > start && self.starts_statement(at) {
                match self.goes_on(at, verb) {
                    Some(next) => verb = next,
                    None => return at,
                }
            } else if depth == 0 && verb == Verb::Insert && self.is(at, "values") {
                verb = Verb::Simple;
            }
        }
        self.batch.len()
    }

    fn starts_statement(&self, at: usize) -> bool {
        let is_join = self.is(at, "merge") && self.is_any(at + 1, &["join", "union"]);
        // `drop table if exists a`, but not `if exists (select …)`
        let is_part_of_drop = self.is(at, "if")
            && self.is(at + 1, "exists")
            && self
                .batch
                .get(at + 2)
                .is_some_and(|token| !token.is_symbol('('));
        self.is_any(at, STARTS) && !is_join && !is_part_of_drop
    }

    /// `None` when the keyword starts another statement.
    fn goes_on(&self, at: usize, verb: Verb) -> Option<Verb> {
        let continues_select =
            self.is(at, "select") && self.is_any(at - 1, &["union", "all", "except", "intersect"]);
        match verb {
            Verb::Whole | Verb::Merge => Some(verb),
            Verb::With => Some(self.verb(at)),
            Verb::Insert if self.is_any(at, &["select", "exec", "execute"]) => Some(self.verb(at)),
            Verb::Update if self.is(at, "set") => Some(Verb::Simple),
            Verb::Select if continues_select => Some(verb),
            Verb::Select | Verb::Insert | Verb::Update | Verb::Simple => None,
        }
    }
}

/// Reserved, so none of them can be a name without quotes.
const STARTS: &[&str] = &[
    "alter",
    "backup",
    "begin",
    "bulk",
    "checkpoint",
    "close",
    "commit",
    "create",
    "dbcc",
    "deallocate",
    "declare",
    "delete",
    "deny",
    "drop",
    "exec",
    "execute",
    "goto",
    "grant",
    "if",
    "insert",
    "kill",
    "merge",
    "open",
    "print",
    "raiserror",
    "reconfigure",
    "restore",
    "return",
    "revert",
    "revoke",
    "rollback",
    "save",
    "select",
    "set",
    "setuser",
    "shutdown",
    "truncate",
    "update",
    "use",
    "waitfor",
    "while",
];

/// None of the keywords in `STARTS` belongs to one of these.
const SIMPLE: &[&str] = &[
    "begin",
    "commit",
    "delete",
    "drop",
    "exec",
    "execute",
    "kill",
    "print",
    "raiserror",
    "rollback",
    "save",
    "set",
    "truncate",
    "use",
    "waitfor",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn split(source: &str) -> Vec<&str> {
        let statements = statements(source);
        let ranges = statements.into_iter().map(|statement| statement.range);
        ranges.map(|range| &source[range]).collect()
    }

    const PIECES: &[(&str, &[&str])] = &[
        ("", &[]),
        (" ; -- a\n ;", &[]),
        ("select 1; select 2;", &["select 1", "select 2"]),
        ("select 1 select 2", &["select 1", "select 2"]),
        ("select 1 -- ;\nselect 2", &["select 1", "select 2"]),
        ("select 1 delete t", &["select 1", "delete t"]),
        (
            "select 1 union all select 2",
            &["select 1 union all select 2"],
        ),
        (
            "with a as (select 1 x) select * from a delete t",
            &["with a as (select 1 x) select * from a", "delete t"],
        ),
        (
            "with a (b) as (select 1 x) (select * from a) select 2",
            &["with a (b) as (select 1 x) (select * from a)", "select 2"],
        ),
        (
            "insert into t (a) select 1 select 2",
            &["insert into t (a) select 1", "select 2"],
        ),
        (
            "insert t values (1) select 2",
            &["insert t values (1)", "select 2"],
        ),
        ("insert t exec p select 2", &["insert t exec p", "select 2"]),
        (
            "update t set a = 1 update t set a = 2",
            &["update t set a = 1", "update t set a = 2"],
        ),
        (
            "merge t using s on 1 = 1 when matched then update set a = 1; select 1",
            &[
                "merge t using s on 1 = 1 when matched then update set a = 1;",
                "select 1",
            ],
        ),
        (
            "select * from a inner merge join b on 1 = 1",
            &["select * from a inner merge join b on 1 = 1"],
        ),
        (
            "begin tran delete t commit",
            &["begin tran", "delete t", "commit"],
        ),
        (
            "select * from t with (nolock)",
            &["select * from t with (nolock)"],
        ),
        ("grant select on t to a", &["grant select on t to a"]),
        (
            "insert t values (1); select scope_identity()\ngo\nselect 1; select 2",
            &[
                "insert t values (1); select scope_identity()",
                "select 1",
                "select 2",
            ],
        ),
        (
            "delete t select @@ROWCOUNT",
            &["delete t select @@ROWCOUNT"],
        ),
        (
            "drop table if exists t; create table t (a int); select 1",
            &[
                "drop table if exists t",
                "create table t (a int)",
                "select 1",
            ],
        ),
        (
            "begin tran; delete t; commit",
            &["begin tran", "delete t", "commit"],
        ),
    ];

    #[test]
    fn one_piece_for_each_statement() {
        for (source, expected) in PIECES {
            assert_eq!(split(source), *expected, "{source}");
        }
    }

    #[test]
    fn picking_a_statement_leaves_out_the_one_before() {
        let source = "select 1; delete t; select @@rowcount";
        assert_eq!(split(source), [source]);
        let places: Vec<_> = places(source).into_iter().map(|it| &source[it]).collect();
        assert_eq!(places, ["select 1", "delete t", "select @@rowcount"]);
        assert_eq!(
            split("select 1 scope_identity; delete t"),
            ["select 1 scope_identity", "delete t"]
        );
    }

    #[test]
    fn a_batch_that_belongs_together_is_one_piece() {
        for source in [
            "declare @a int = 1; select @a",
            "select 1; declare @a int = 1; select @a",
            "if 1 = 1 select 1; select 2",
            "print 'a' if exists (select 1) select 1; select 2",
            "begin select 1; select 2 end",
            "again: select 1; goto again",
            "create procedure p as select 1; delete t",
        ] {
            assert_eq!(split(source), [source]);
        }
        assert_eq!(
            split("select 1; create or alter trigger a on t for insert as delete t; select 2"),
            [
                "select 1",
                "create or alter trigger a on t for insert as delete t; select 2"
            ]
        );
    }

    #[test]
    fn go_ends_a_batch_only_on_a_line_of_its_own() {
        for (source, expected) in [
            (
                "declare @a int\nGO\nselect 1",
                &["declare @a int", "select 1"][..],
            ),
            ("select 1\r\n go \r\nselect 2", &["select 1", "select 2"]),
            ("select 1 go", &["select 1 go"]),
            ("select '\ngo\n'", &["select '\ngo\n'"]),
            ("select 1 /*\ngo\n*/ x", &["select 1 /*\ngo\n*/ x"]),
        ] {
            assert_eq!(split(source), expected, "{source}");
        }
    }
}
