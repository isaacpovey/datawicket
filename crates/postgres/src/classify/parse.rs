use pg_query::{
    ParserOptions,
    protobuf::{ParseResult, RawStmt},
};

use super::contents::Contents;

/// The parser is C code that cannot be stopped, so what it is given is bounded instead.
const MAX_SOURCE_BYTES: usize = 512 * 1024;
/// A tree takes about a thousand times the memory of its text.
const MAX_STATEMENT_BYTES: usize = 128 * 1024;
/// The scanner reads a run of these again from each character in it, so 1 MB of `/*/*/*…`
/// takes minutes. No operator can be longer than 63.
const OPERATOR_CHARACTERS: &str = "~!@#^&|`?+-*/%<>=";
const MAX_OPERATOR_RUN: usize = 512;

pub(crate) struct Parsed {
    /// Exactly what is labelled and what is sent.
    pub source: String,
    /// Byte offset of `source` in the text it came from.
    pub start: usize,
    pub contents: Contents,
}

/// When the source cannot be split, it comes back whole. The server refuses to prepare
/// more than one statement, so nothing in it can hide behind the first.
pub(crate) fn read(source: &str) -> Vec<Parsed> {
    split(source)
        .unwrap_or_else(|| vec![(0, source)])
        .into_iter()
        .map(|(start, statement)| Parsed {
            source: statement.to_owned(),
            start,
            contents: contents(statement).unwrap_or_else(Contents::not_understood),
        })
        .collect()
}

fn split(source: &str) -> Option<Vec<(usize, &str)>> {
    let is_bounded =
        source.len() <= MAX_SOURCE_BYTES && longest_operator_run(source) <= MAX_OPERATOR_RUN;
    if !is_bounded {
        return None;
    }
    let statements = pg_query::split_with_parser(source).ok()?;
    let base = source.as_ptr().addr();
    Some(
        statements
            .into_iter()
            .map(|statement| (statement.as_ptr().addr() - base, statement))
            .collect(),
    )
}

fn longest_operator_run(source: &str) -> usize {
    source
        .split(|character| !OPERATOR_CHARACTERS.contains(character))
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// Reads the statement by itself, because that is how the server gets it.
fn contents(statement: &str) -> Option<Contents> {
    let statement = parse_one(statement)?.stmt?.node?;
    Some(Contents::of(&statement))
}

pub(crate) fn parse_one(statement: &str) -> Option<RawStmt> {
    match <[RawStmt; 1]>::try_from(parse(statement)?.stmts) {
        Ok([statement]) => Some(statement),
        Err(_) => None,
    }
}

/// Everything that is parsed into a tree goes through here, because of the limits.
pub(crate) fn parse(sql: &str) -> Option<ParseResult> {
    let is_bounded =
        sql.len() <= MAX_STATEMENT_BYTES && longest_operator_run(sql) <= MAX_OPERATOR_RUN;
    if !is_bounded {
        return None;
    }
    let parsed = pg_query::parse(sql, ParserOptions::default()).ok()?;
    Some(parsed.protobuf)
}

#[cfg(test)]
mod tests {
    use datawicket_core::operation::{Risk, Trait};

    use super::*;

    fn is_understood(statement: &Parsed) -> bool {
        !statement.contents.traits.contains(&Trait::NotUnderstood)
    }

    #[test]
    fn splits_where_the_grammar_does() {
        for (source, expected) in [
            ("", &[][..]),
            (" ; -- nothing\n;", &[]),
            ("select 1", &[(0, "select 1")]),
            (
                "select ';'; select $$;$$",
                &[(0, "select ';'"), (12, "select $$;$$")],
            ),
            (
                "/* a; */ select 1 /* b; */; select 2",
                &[(9, "select 1 /* b; */"), (28, "select 2")],
            ),
            (
                "select 'é';select 2",
                &[(0, "select 'é'"), (12, "select 2")],
            ),
            (
                "create function f() returns int begin atomic select 1; select 2; end; select 3",
                &[
                    (
                        0,
                        "create function f() returns int begin atomic select 1; select 2; end",
                    ),
                    (70, "select 3"),
                ],
            ),
        ] {
            let statements = read(source);
            let found: Vec<_> = statements
                .iter()
                .map(|statement| (statement.start, statement.source.as_str()))
                .collect();
            assert_eq!(found, expected, "{source}");
            assert!(statements.iter().all(is_understood), "{source}");
        }
    }

    #[test]
    fn a_source_that_does_not_parse_stays_whole() {
        for source in [
            "select 1; select from where",
            "select 1; '",
            "select 1\0; select 2",
        ] {
            let statements = read(source);
            assert_eq!(statements.len(), 1, "{source}");
            assert_eq!(statements[0].source, source);
            assert!(!is_understood(&statements[0]));
            assert_eq!(statements[0].contents.risk, Risk::High);
        }
    }

    #[test]
    fn hostile_sources_are_given_up_on_quickly() {
        let nested = |open: &str, close: &str| {
            let depth = 50_000;
            format!("select {}1{}", open.repeat(depth), close.repeat(depth))
        };
        for source in [
            nested("(", ")"),
            nested("(select ", ")"),
            nested("- ", ""),
            nested("not ", ""),
            nested("abs(", ")"),
            nested("array[", "]"),
            nested("case when true then ", " end"),
            nested("", "::int"),
            nested("", "+1"),
            nested("", " union select 1"),
            format!("select {}", "/*".repeat(MAX_SOURCE_BYTES / 4)),
            format!("select 1 {}", "/".repeat(MAX_SOURCE_BYTES / 2)),
            format!("select {}1", "1,".repeat(MAX_STATEMENT_BYTES)),
            format!("select '{}'", "x".repeat(MAX_SOURCE_BYTES)),
            "select 1;".repeat(MAX_SOURCE_BYTES / 8),
        ] {
            let started = std::time::Instant::now();
            assert!(!read(&source).iter().any(is_understood));
            assert!(started.elapsed().as_secs() < 20);
        }
    }

    #[test]
    fn nothing_too_large_reaches_the_parser() {
        let long = format!("select '{}'", "x".repeat(MAX_STATEMENT_BYTES));
        let operators = format!("select 1 /{}/", "*".repeat(MAX_OPERATOR_RUN));
        assert!(parse_one("select 1").is_some());
        assert!(parse_one(&long).is_none());
        assert!(parse_one(&operators).is_none());
    }

    #[test]
    fn long_lists_are_read() {
        let values = "(1, 'paid', null), ".repeat(3_000);
        let source = format!("insert into orders values {values} (1, 'paid', null)");
        assert!(read(&source).iter().all(is_understood));
    }
}
