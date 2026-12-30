use super::words::{AFTER_TABLES, NOT_AN_ALIAS, NOT_IN_A_READ, is_in};
use crate::sql::{Kind, Token};

/// Whether it is no name without quotes.
pub(crate) fn is_reserved(word: &str) -> bool {
    [NOT_IN_A_READ, AFTER_TABLES, NOT_AN_ALIAS, OTHER_KEYWORDS]
        .iter()
        .any(|words| is_in(words, word))
}

/// Whether a `(` here can be the start of another statement. `select 1 (select 2)` are two.
pub(super) fn may_start_a_query((source, tokens): (&str, &[Token]), at: usize) -> bool {
    let is_open = |token: &Token| token.is_symbol('(');
    if at == 0 || !tokens.get(at).is_some_and(is_open) {
        return false;
    }
    let first = tokens[at..].iter().find(|token| !is_open(token));
    let word_before = |back: usize, words: &[&str]| {
        let token = at.checked_sub(back).and_then(|at| tokens.get(at));
        token.is_some_and(|it| it.kind == Kind::Word && is_in(words, it.text(source)))
    };
    let goes_on = match tokens[at - 1].kind {
        // `output deleted.*`
        Kind::Symbol('*') => !(at > 1 && tokens[at - 2].is_symbol('.')),
        Kind::Symbol(symbol) => symbol != ')',
        Kind::Word if word_before(2, &["default"]) => false,
        Kind::Word => word_before(1, BEFORE_A_QUERY),
        Kind::Quoted | Kind::Variable | Kind::Text | Kind::Number | Kind::Unknown => false,
    };
    !goes_on && first.is_some_and(|first| first.is(source, "select"))
}

/// Keywords that a query in parentheses can follow within a statement.
const BEFORE_A_QUERY: &[&str] = &[
    "all",
    "and",
    "any",
    "as",
    "between",
    "by",
    "case",
    "distinct",
    "else",
    "except",
    "exists",
    "from",
    "in",
    "intersect",
    "join",
    "like",
    "not",
    "on",
    "or",
    "select",
    "some",
    "then",
    "top",
    "union",
    "values",
    "when",
    "where",
];

/// The other reserved words. None of them is a name without quotes.
const OTHER_KEYWORDS: &[&str] = &[
    "all",
    "and",
    "any",
    "as",
    "asc",
    "between",
    "browse",
    "by",
    "cascade",
    "case",
    "clustered",
    "coalesce",
    "collate",
    "column",
    "compute",
    "constraint",
    "contains",
    "containstable",
    "convert",
    "current",
    "current_date",
    "current_time",
    "current_timestamp",
    "current_user",
    "database",
    "desc",
    "distinct",
    "distributed",
    "double",
    "else",
    "end",
    "escape",
    "exists",
    "external",
    "file",
    "fillfactor",
    "foreign",
    "freetext",
    "freetexttable",
    "from",
    "function",
    "holdlock",
    "identity",
    "identitycol",
    "in",
    "index",
    "is",
    "key",
    "like",
    "national",
    "nonclustered",
    "not",
    "null",
    "nullif",
    "of",
    "off",
    "offsets",
    "opendatasource",
    "openquery",
    "openrowset",
    "openxml",
    "or",
    "over",
    "percent",
    "plan",
    "precision",
    "primary",
    "public",
    "read",
    "references",
    "restrict",
    "rowcount",
    "rowguidcol",
    "rule",
    "schema",
    "semantickeyphrasetable",
    "semanticsimilaritydetailstable",
    "semanticsimilaritytable",
    "session_user",
    "some",
    "system_user",
    "table",
    "then",
    "to",
    "top",
    "try_convert",
    "tsequal",
    "unique",
    "user",
    "varying",
    "view",
    "when",
    "within",
];
