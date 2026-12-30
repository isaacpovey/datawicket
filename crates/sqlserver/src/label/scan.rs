mod calls;
mod made_here;
mod tables;

use std::collections::BTreeSet;

use self::made_here::MadeHere;
use super::{
    reserved::is_reserved,
    words::{AFTER_TABLES, LOCKS, NAMES_TOO, NOT_IN_A_READ, REACH_OUTSIDE, is_in},
};
use crate::sql::{Kind, Name, NameReader, Token};

/// What the text of a statement says, before anyone asks the server what its names stand for.
#[derive(Debug, Default)]
pub(super) struct Scan {
    /// Tables and views, without the names that the statement makes itself.
    pub sources: BTreeSet<Name>,
    /// Functions that are not built in.
    pub functions: BTreeSet<Name>,
    /// Of the statement itself, not of the queries inside it. A table without one can be named
    /// by the last part of its name.
    pub aliases: Vec<(String, Name)>,
    /// What the statement calls its own queries, by `with`.
    pub queries: BTreeSet<String>,
    /// The same for those in its `from`.
    pub queries_in_from: BTreeSet<String>,
    /// Some of `sources`. When the server knows no object of that name, each is one of `queries`
    /// or a function that comes with the server.
    pub maybe_not_there: BTreeSet<Name>,
    /// Where `output … into` puts rows.
    pub filled: BTreeSet<Name>,
    /// Keywords that a query does not have, in lower case and in order.
    pub other_words: Vec<String>,
    pub findings: BTreeSet<Finding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Finding {
    /// Something in it may mean anything.
    Unknown,
    ReachesOutside,
    /// A function that comes with the server, but that nobody here has heard of.
    UnknownFunction,
    /// A method of a value.
    Method,
    Locks,
    TakesFromSequence,
}

pub(super) const EXECUTE_AS: &str = "execute as";

/// What is known about the tokens between two parentheses.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Frame {
    /// Such as the arguments of a function.
    #[default]
    Values,
    Query,
    /// In a list of tables, after one of them.
    Tables,
    /// The next name is one of a table.
    TableNext,
}

impl Frame {
    /// A keyword or a variable is there instead.
    fn without_table(self) -> Self {
        match self {
            Self::TableNext => Self::Tables,
            Self::Values | Self::Query | Self::Tables => self,
        }
    }
}

pub(super) struct Scanner<'a> {
    source: &'a str,
    tokens: &'a [Token],
    frames: Vec<Frame>,
    /// How many frames there are around the outermost query inside the statement.
    query_inside: Option<usize>,
    made_here: Vec<MadeHere>,
    scan: Scan,
}

impl<'a> Scanner<'a> {
    pub(super) fn scan((source, tokens): (&'a str, &'a [Token])) -> Scan {
        let mut scanner = Self {
            source,
            tokens,
            frames: vec![Frame::default()],
            query_inside: None,
            made_here: vec![],
            scan: Scan::default(),
        };
        scanner.find_names_made_here();
        let mut at = 0;
        while at < tokens.len() {
            at += scanner.take(at).max(1);
        }
        scanner.scan
    }

    fn is(&self, at: usize, word: &str) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is(self.source, word))
    }

    fn is_symbol(&self, at: usize, symbol: char) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is_symbol(symbol))
    }

    fn text(&self, at: usize) -> &'a str {
        let token = self.tokens.get(at);
        token.map_or("", |token| token.text(self.source))
    }

    fn word_before(&self, at: usize, words: &[&str]) -> bool {
        let before = at.checked_sub(1).and_then(|at| self.tokens.get(at));
        before
            .is_some_and(|token| token.kind == Kind::Word && is_in(words, token.text(self.source)))
    }

    fn name_at(&self, at: usize) -> Option<(Name, usize)> {
        NameReader {
            source: self.source,
            tokens: self.tokens.get(at..)?,
        }
        .read()
    }

    /// How many tokens it took.
    fn take(&mut self, at: usize) -> usize {
        match self.tokens[at].kind {
            Kind::Unknown => {
                self.scan.findings.insert(Finding::Unknown);
                1
            }
            Kind::Symbol(symbol) => {
                self.symbol(symbol);
                1
            }
            Kind::Variable => {
                *self.top() = self.top().without_table();
                1
            }
            Kind::Word | Kind::Quoted => self.word(at),
            Kind::Text | Kind::Number => 1,
        }
    }

    fn top(&mut self) -> &mut Frame {
        if self.frames.is_empty() {
            self.frames.push(Frame::default());
        }
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn symbol(&mut self, symbol: char) {
        match symbol {
            '(' => {
                // `from (a join b on …)`, or a query, whose `select` ends the list.
                let inner = match self.top() {
                    Frame::TableNext => Frame::TableNext,
                    Frame::Values | Frame::Query | Frame::Tables => Frame::Values,
                };
                *self.top() = self.top().without_table();
                self.frames.push(inner);
            }
            ')' => {
                self.frames.pop();
                let around = self.frames.len();
                self.query_inside = self.query_inside.filter(|depth| *depth <= around);
            }
            ',' if *self.top() == Frame::Tables => *self.top() = Frame::TableNext,
            _ => {}
        }
    }

    fn word(&mut self, at: usize) -> usize {
        if self.tokens[at].kind == Kind::Word && self.keyword(at) {
            return 1;
        }
        let Some((name, used)) = self.name_at(at) else {
            let all_columns = self.all_columns(at);
            if all_columns.is_none() {
                self.scan.findings.insert(Finding::Unknown);
            }
            return all_columns.unwrap_or(1);
        };
        for part in at + 1..at + used {
            let word = self.text(part);
            if self.tokens[part].kind == Kind::Word && is_in(NOT_IN_A_READ, word) {
                self.scan.other_words.push(word.to_ascii_lowercase());
            }
        }
        let is_called = self.is_symbol(at + used, '(');
        let is_table = *self.top() == Frame::TableNext;
        *self.top() = self.top().without_table();
        if self.is_member_of_a_type(at) {
            self.member(at);
            return used;
        }
        if is_called {
            if is_table {
                self.keep_alias(self.after_parentheses(at + used), &name);
            }
            self.call((at, is_table), name);
            return used;
        }
        if !is_table {
            self.name_of_a_query(at, name);
            return used;
        }
        let alias = self.keep_alias(at + used, &name);
        self.source(at, name);
        used + alias
    }

    /// False for a name.
    fn keyword(&mut self, at: usize) -> bool {
        let word = self.text(at).to_ascii_lowercase();
        if *self.top() == Frame::TableNext && is_in(NAMES_TOO, &word) {
            return false;
        }
        let is_table_next = match &*word {
            // Not `trim(a from b)`, nor `a is distinct from b`.
            "from" => {
                !self.word_before(at, &["distinct"])
                    && (self.frames.len() == 1 || *self.top() != Frame::Values)
            }
            "join" | "apply" | "using" => true,
            _ => false,
        };
        if is_table_next {
            *self.top() = Frame::TableNext;
            return true;
        }
        if self.ends_tables(at, &word) {
            *self.top() = Frame::Query;
        }
        if word == "select" && self.frames.len() > 1 {
            self.query_inside.get_or_insert(self.frames.len());
        }
        self.finding(at, &word);
        if !is_reserved(&word) {
            return false;
        }
        *self.top() = self.top().without_table();
        if is_in(SEARCHES, &word)
            && let Some(table) = self.table_at(at + 2)
        {
            self.scan.sources.insert(table);
        }
        let is_filled = word == "into" && !self.word_before(at, &["insert", "merge"]);
        if is_filled && let Some(table) = self.table_at(at + 1) {
            self.scan.filled.insert(table);
        }
        // Not the `end` of a `case`.
        let is_command = word == "end" && self.is(at + 1, "conversation");
        if is_command || is_in(NOT_IN_A_READ, &word) {
            self.other_word(at, word);
        }
        true
    }

    fn ends_tables(&self, at: usize, word: &str) -> bool {
        let is_part = match word {
            "for" => self.is(at + 1, "system_time") || self.is(at + 1, "path"),
            // It can be the alias of a table too, which no value comes after.
            "output" => self.tokens.get(at + 1).is_none_or(|next| match next.kind {
                Kind::Word => is_reserved(next.text(self.source)),
                Kind::Symbol(_) => true,
                Kind::Quoted | Kind::Variable | Kind::Text | Kind::Number | Kind::Unknown => false,
            }),
            _ => false,
        };
        is_in(AFTER_TABLES, word) && !is_part
    }

    fn finding(&mut self, at: usize, word: &str) {
        let finding = if is_in(REACH_OUTSIDE, word) {
            Finding::ReachesOutside
        } else if is_in(LOCKS, word) && self.is_hint(at) {
            Finding::Locks
        } else if word == "next" && self.is(at + 1, "value") && self.is(at + 2, "for") {
            Finding::TakesFromSequence
        } else {
            return;
        };
        self.scan.findings.insert(finding);
    }

    /// `with (updlock, rowlock)`, or the old `from t (updlock)`.
    fn is_hint(&self, at: usize) -> bool {
        let next = self.tokens.get(at + 1);
        at > 0
            && !self.is_symbol(at - 1, '.')
            && next.is_some_and(|next| match next.kind {
                Kind::Symbol(symbol) => [',', ')', '('].contains(&symbol),
                Kind::Word => true,
                Kind::Quoted | Kind::Variable | Kind::Text | Kind::Number | Kind::Unknown => false,
            })
    }

    fn other_word(&mut self, at: usize, word: String) {
        if self.belongs_in_a_read(at, &word) {
            return;
        }
        // How a module says whose rights it has.
        let is_as = matches!(&*word, "exec" | "execute") && self.is(at + 1, "as");
        let word = if is_as { EXECUTE_AS.to_owned() } else { word };
        self.scan.other_words.push(word);
    }

    fn belongs_in_a_read(&self, at: usize, word: &str) -> bool {
        match word {
            "merge" => self.is(at + 1, "join") || self.is(at + 1, "union"),
            // `offset 0 rows fetch next 5 rows only`
            "fetch" => self.word_before(at, &["row", "rows"]),
            // Into a variable, which ends with the batch.
            "insert" | "into" => {
                let next = if self.is(at + 1, "into") {
                    at + 2
                } else {
                    at + 1
                };
                let next = self.tokens.get(next);
                next.is_some_and(|token| token.kind == Kind::Variable)
            }
            "declare" | "set" => {
                let next = self.tokens.get(at + 1);
                next.is_some_and(|token| token.kind == Kind::Variable)
            }
            "print" => true,
            "bulk" => at > 1 && self.is(at - 2, "openrowset"),
            "use" => {
                let is_listed = at > 0
                    && ['(', ',']
                        .iter()
                        .any(|symbol| self.is_symbol(at - 1, *symbol));
                is_listed && (self.is(at + 1, "hint") || self.is(at + 1, "plan"))
            }
            _ => false,
        }
    }
}

/// Functions whose first argument is a table.
const SEARCHES: &[&str] = &[
    "containstable",
    "freetexttable",
    "semantickeyphrasetable",
    "semanticsimilaritydetailstable",
    "semanticsimilaritytable",
];
