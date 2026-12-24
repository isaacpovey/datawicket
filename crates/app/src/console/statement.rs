use std::{ops::Range, sync::Arc};

use datawicket_core::engine::Engine;
use gpui_component::input::Rope;

/// Looking for statements in more text than this takes too long to wait for.
pub const SEARCHED_BYTES: usize = 4 * 1024 * 1024;

/// In characters. An underline that goes on after this says nothing more.
const LONGEST_WORD: usize = 200;
/// In characters, on each side of the position.
const LONGEST_LINE: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Exactly(Range<usize>),
    StatementAt(usize),
}

/// The part of the text that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub text: Arc<String>,
    /// Where it starts in the editor, in bytes.
    pub start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSource {
    Blank,
    TooLong,
}

/// Can take a while. Never call it on the UI thread.
pub fn find_source(engine: &dyn Engine, text: &Rope, wanted: Wanted) -> Result<Source, NoSource> {
    let range = match wanted {
        Wanted::Exactly(range) => range,
        Wanted::StatementAt(_) if text.len() > SEARCHED_BYTES => return Err(NoSource::TooLong),
        Wanted::StatementAt(cursor) => {
            let text = text.to_string();
            statement_at(&engine.statements(&text), &text, cursor).ok_or(NoSource::Blank)?
        }
    };
    let source = Source {
        text: Arc::new(text.slice(range.clone()).to_string()),
        start: range.start,
    };
    if source.text.trim().is_empty() {
        return Err(NoSource::Blank);
    }
    Ok(source)
}

/// The statement the cursor is in, or that ends on the cursor's line. Between two statements it
/// is the next one, and after the last one it is the last.
fn statement_at(statements: &[Range<usize>], text: &str, cursor: usize) -> Option<Range<usize>> {
    let holds_cursor =
        |statement: &&Range<usize>| (statement.start..=statement.end).contains(&cursor);
    let before = statements.iter().rfind(|statement| statement.end < cursor);
    let ends_on_this_line = |statement: &&Range<usize>| {
        !text
            .get(statement.end..cursor)
            .is_some_and(|between| between.contains('\n'))
    };
    let after = || statements.iter().find(|statement| statement.start > cursor);
    statements
        .iter()
        .find(holds_cursor)
        .or_else(|| before.filter(ends_on_this_line))
        .or_else(after)
        .or(before)
        .cloned()
}

/// What to underline for an error at this position. An error at the end of the text belongs to
/// the last thing in it. Reads only what is around the position.
pub fn word_at(text: &Rope, position: usize) -> Option<Range<usize>> {
    let is_in_word = |character: &char| character.is_alphanumeric() || *character == '_';
    let length = |characters: &mut dyn Iterator<Item = char>| -> usize {
        characters.take(LONGEST_WORD).map(char::len_utf8).sum()
    };
    let start = position.min(text.len());
    if !text.is_char_boundary(start) {
        return None;
    }
    let first = text.chars_at(start).next();
    let Some(first) = first.filter(|first| !first.is_whitespace()) else {
        let mut before = text.chars_at(start).reversed();
        let is_space = |character: &char| character.is_whitespace();
        let end = start - length(&mut before.by_ref().take_while(is_space));
        let last = text.chars_at(end).reversed().next();
        let last = last.filter(|last| !last.is_whitespace())?;
        return Some(end - last.len_utf8()..end);
    };
    let word = length(&mut text.chars_at(start).take_while(is_in_word));
    Some(start..start + word.max(first.len_utf8()))
}

/// The whole line without the spaces around it, for an error that is about more than one word.
pub fn line_at(text: &Rope, position: usize) -> Option<Range<usize>> {
    let position = position.min(text.len());
    if !text.is_char_boundary(position) {
        return None;
    }
    let is_on_line = |character: &char| *character != '\n';
    let before = text.chars_at(position).reversed().take_while(is_on_line);
    let before: Vec<char> = before.take(LONGEST_LINE).collect();
    let after = text.chars_at(position).take_while(is_on_line);
    let line: String = before
        .iter()
        .rev()
        .copied()
        .chain(after.take(LONGEST_LINE))
        .collect();
    let start = position - before.iter().map(|it| it.len_utf8()).sum::<usize>();
    let start = start + line.len() - line.trim_start().len();
    let end = start + line.trim().len();
    (start < end).then_some(start..end)
}

#[cfg(test)]
mod tests {
    use datawicket_postgres::PostgresEngine;

    use super::*;

    /// The text with the cursor as `|`, and what runs.
    const CASES: &[(&str, &str)] = &[
        ("select 1|", "select 1"),
        ("sel|ect 1; select 2", "select 1"),
        ("select 1;| select 2", "select 1"),
        ("select 1; |select 2", "select 2"),
        ("select 1; sele|ct 2", "select 2"),
        ("select 1;  |  select 2", "select 1"),
        ("select 1;\n|\nselect 2;", "select 2"),
        ("select 1;\n-- about| two\nselect 2;", "select 2"),
        ("select 1; -- about| one\nselect 2;", "select 1"),
        ("|\n\nselect 1;", "select 1"),
        ("select 1;\n\n|", "select 1"),
        (
            "select ';| not the end'; select 2",
            "select '; not the end'",
        ),
        ("select E'\\';| no'; select 2", "select E'\\'; no'"),
        (
            "select 1 /* a; /* b;| */ */ + 1; select 2",
            "select 1 /* a; /* b; */ */ + 1",
        ),
        (
            "do $$ begin perform 1;| end $$; select 2",
            "do $$ begin perform 1; end $$",
        ),
        (
            "do $do$ begin perform $$;$$;| end $do$; select 2",
            "do $do$ begin perform $$;$$; end $do$",
        ),
        ("select \"a;|b\"; select 2", "select \"a;b\""),
        ("select 'é😀'; select '|é'", "select 'é'"),
        ("selec oops|; select 2", "selec oops"),
        ("select 1; select (|", "select ("),
    ];

    fn found(text: &str) -> Result<Source, NoSource> {
        let cursor = text.find('|').unwrap();
        let text = Rope::from(text.replacen('|', "", 1).as_str());
        find_source(
            &PostgresEngine::default(),
            &text,
            Wanted::StatementAt(cursor),
        )
    }

    #[test]
    fn runs_the_statement_under_the_cursor() {
        for (text, expected) in CASES {
            let source = found(text).unwrap();
            assert_eq!(source.text.as_str(), *expected, "{text}");
            let whole = text.replacen('|', "", 1);
            assert!(whole[source.start..].starts_with(expected), "{text}");
        }
    }

    #[test]
    fn an_error_underlines_the_word_it_is_about() {
        for (text, position, expected) in [
            ("select nme from t", 7, Some("nme")),
            ("select 'é' frm t", 12, Some("frm")),
            ("select )", 7, Some(")")),
            ("select (é ", 100, Some("é")),
            ("select 1,\n from t", 9, Some(",")),
            ("select 'é'", 9, None),
            ("", 0, None),
        ] {
            let word = word_at(&Rope::from(text), position);
            assert_eq!(word.map(|word| &text[word]), expected, "{text}");
        }
    }

    #[test]
    fn an_error_in_a_script_underlines_its_line() {
        for (text, position, expected) in [
            ("let a = 1;\n  a.b.c();  \nlet d", 18, Some("a.b.c();")),
            ("let a = 1;\n  a.b.c();", 11, Some("a.b.c();")),
            ("print('é')", 0, Some("print('é')")),
            ("let a = (", 100, Some("let a = (")),
            ("let a\n\nlet b", 6, None),
            ("", 0, None),
        ] {
            let line = line_at(&Rope::from(text), position);
            assert_eq!(line.map(|line| &text[line]), expected, "{text}");
        }
    }

    #[test]
    fn an_error_reads_only_what_is_around_it() {
        let long = 10_000;
        let word = Rope::from("x".repeat(long).as_str());
        let blank = Rope::from(" ".repeat(long).as_str());
        assert_eq!(word_at(&word, 0), Some(0..LONGEST_WORD));
        assert_eq!(word_at(&blank, long), None);
    }

    #[test]
    fn runs_a_selection_as_it_is() {
        let text = Rope::from("select 1; select 2");
        let engine = PostgresEngine::default();
        let selected = find_source(&engine, &text, Wanted::Exactly(7..17)).unwrap();
        assert_eq!((selected.text.as_str(), selected.start), ("1; select ", 7));
    }

    #[test]
    fn finds_nothing_to_run_in_blank_text() {
        for text in ["|", " \n|\n", "-- only a comment|"] {
            assert_eq!(found(text), Err(NoSource::Blank), "{text}");
        }
        let text = Rope::from("select 1;  ");
        let blank = find_source(&PostgresEngine::default(), &text, Wanted::Exactly(9..11));
        assert_eq!(blank, Err(NoSource::Blank));
    }

    #[test]
    fn does_not_look_through_a_very_long_text() {
        let text = Rope::from("x".repeat(SEARCHED_BYTES + 1).as_str());
        let engine = PostgresEngine::default();
        let searched = find_source(&engine, &text, Wanted::StatementAt(0));
        assert_eq!(searched, Err(NoSource::TooLong));
    }
}
