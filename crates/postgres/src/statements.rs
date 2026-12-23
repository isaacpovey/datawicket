use std::ops::Range;

use pg_query::protobuf::{ScanToken, Token};

use crate::classify::is_quick_to_scan;

/// Splits on tokens, because the parser refuses the whole source while any statement in
/// it is half typed.
pub(crate) fn statements(source: &str) -> Vec<Range<usize>> {
    // With no tokens at all, `scan_tokens` builds a slice from a null pointer.
    if source.trim().is_empty() {
        return vec![];
    }
    let scanned = is_quick_to_scan(source).then(|| pg_query::scan_tokens(source));
    let Some(Ok(tokens)) = scanned else {
        // An open quote or comment hides where every later statement ends.
        return std::iter::once(0..source.len()).collect();
    };
    let mut nesting = Nesting::default();
    tokens
        .iter()
        .filter_map(significant)
        .collect::<Vec<_>>()
        .split(|(token, _)| nesting.ends_statement(*token))
        .filter_map(|statement| {
            let (_, first) = statement.first()?;
            let (_, last) = statement.last()?;
            Some(first.start..last.end)
        })
        .collect()
}

fn significant(scanned: &ScanToken) -> Option<(Token, Range<usize>)> {
    let start = usize::try_from(scanned.start).ok()?;
    let end = usize::try_from(scanned.end).ok()?;
    let token = Token::try_from(scanned.token).ok()?;
    let is_comment = matches!(token, Token::SqlComment | Token::CComment);
    (!is_comment).then_some((token, start..end))
}

/// A semicolon inside brackets belongs to `create rule`, and one inside
/// `begin atomic … end` to a function's body.
#[derive(Default)]
struct Nesting {
    brackets: usize,
    /// The body itself and each open `case`, which also closes with `end`.
    bodies: usize,
    after_begin: bool,
}

impl Nesting {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Postgres has hundreds of tokens and only these nest"
    )]
    fn ends_statement(&mut self, token: Token) -> bool {
        let after_begin = std::mem::replace(&mut self.after_begin, token == Token::BeginP);
        match token {
            Token::Ascii40 => self.brackets += 1,
            Token::Ascii41 => self.brackets = self.brackets.saturating_sub(1),
            Token::Atomic if after_begin => self.bodies += 1,
            Token::Case if self.bodies > 0 => self.bodies += 1,
            Token::EndP => self.bodies = self.bodies.saturating_sub(1),
            _ => {}
        }
        token == Token::Ascii59 && self.brackets == 0 && self.bodies == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::{parse, read};

    /// A source and its statements.
    const CASES: &[(&str, &[&str])] = &[
        ("", &[]),
        (" \n ", &[]),
        (";;", &[]),
        ("-- nothing yet\n/* or here */", &[]),
        ("select 1", &["select 1"]),
        ("select 1; select 2;", &["select 1", "select 2"]),
        ("-- why\nselect 1 -- done\n;", &["select 1"]),
        (
            "select ';' , 'it''s;'; select 2",
            &["select ';' , 'it''s;'", "select 2"],
        ),
        (r"select e'\';'; select 2", &[r"select e'\';'", "select 2"]),
        (r"select '\'; select 2", &[r"select '\'", "select 2"]),
        (
            r#"select "a;b" from "c"";"; select 2"#,
            &[r#"select "a;b" from "c"";""#, "select 2"],
        ),
        (
            "select 1 /* a; /* b; */ c; */ + 1; select 2",
            &["select 1 /* a; /* b; */ c; */ + 1", "select 2"],
        ),
        (
            "select 1 -- not; here\n+ 1; select 2",
            &["select 1 -- not; here\n+ 1", "select 2"],
        ),
        (
            "do $$ begin; end $$; select 2",
            &["do $$ begin; end $$", "select 2"],
        ),
        (
            "do $a$ $$;$$ ; $b$ $a$; select $1",
            &["do $a$ $$;$$ ; $b$ $a$", "select $1"],
        ),
        (
            "create rule r as on insert to t do (select 1; select 2); select 3",
            &[
                "create rule r as on insert to t do (select 1; select 2)",
                "select 3",
            ],
        ),
        (
            "create function f() returns int begin atomic select case when true then 1 end; select 2; end; select 3",
            &[
                "create function f() returns int begin atomic select case when true then 1 end; select 2; end",
                "select 3",
            ],
        ),
        (
            "begin; select case when true then 1 end; end; select 3",
            &[
                "begin",
                "select case when true then 1 end",
                "end",
                "select 3",
            ],
        ),
        ("selec 1; select 2; fro", &["selec 1", "select 2", "fro"]),
        ("select 1 from; select 2", &["select 1 from", "select 2"]),
        (
            "select 'é;🦀' as naïve; select 'ü'",
            &["select 'é;🦀' as naïve", "select 'ü'"],
        ),
    ];

    #[test]
    fn each_statement_has_its_own_range() {
        for (source, expected) in CASES {
            let found: Vec<_> = statements(source)
                .into_iter()
                .map(|range| &source[range])
                .collect();
            assert_eq!(&found, expected, "{source}");
        }
    }

    /// What runs is labelled from the ranges that the parser gives.
    #[test]
    fn statements_start_where_the_parser_says() {
        let parsed: Vec<_> = CASES
            .iter()
            .filter(|(source, _)| parse(source).is_some())
            .collect();
        assert!(parsed.len() > 10);
        for (source, _) in parsed {
            let starts: Vec<_> = statements(source).iter().map(|range| range.start).collect();
            let expected: Vec<_> = read(source).iter().map(|parsed| parsed.start).collect();
            assert_eq!(starts, expected, "{source}");
        }
    }

    #[test]
    fn hostile_sources_are_given_up_on_quickly() {
        for source in [
            format!("select {}", "/*".repeat(250_000)),
            format!("select 1 {}", "/".repeat(500_000)),
        ] {
            let started = std::time::Instant::now();
            assert_eq!(statements(&source).len(), 1);
            assert!(started.elapsed().as_secs() < 5);
        }
    }

    #[test]
    fn a_source_that_cannot_be_scanned_is_one_statement() {
        for source in [
            "select 1; select 'open",
            "select 1; /* open",
            "select 1; do $$ open",
            "select 1;\0 select 2",
        ] {
            let whole: Vec<_> = std::iter::once(0..source.len()).collect();
            assert_eq!(statements(source), whole, "{source}");
        }
    }
}
