//! The whole source as it is shown. Nothing in it can hide something else.

use std::ops::Range;

use datawicket_core::engine::Language;

use crate::{agents::Drawing, console::count};

/// A line that is longer than this is shown in several pieces, so that drawing one costs little.
const LONGEST_PIECE: usize = 300;
const TAB: &str = "    ";

/// A line, or a part of a long one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// Of the source.
    pub range: Range<usize>,
    /// Only for the start of a line.
    pub line: Option<usize>,
}

pub const BOX_LABEL: &str = "What it wants to run";

/// What a screen reader gets for the box around them. A long source scrolls in it.
pub fn box_label((pieces, most_in_full): (&[Piece], usize)) -> String {
    let counted = |number: usize, what| count(u64::try_from(number).unwrap_or(u64::MAX), what);
    let lines = pieces.iter().filter(|piece| piece.line.is_some()).count();
    let parts = match lines == pieces.len() {
        true => String::new(),
        false => format!(" in {}", counted(pieces.len(), "part")),
    };
    match pieces.len() > most_in_full {
        true => format!(
            "{BOX_LABEL}. It has {}{parts}, and only what is in view is read. Page Down scrolls to \
             the rest.",
            counted(lines, "line")
        ),
        false => BOX_LABEL.to_owned(),
    }
}

/// Everything in the source but the line breaks.
pub fn pieces((source, language): (&str, Option<Language>)) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (index, line) in lines((source, language)).into_iter().enumerate() {
        let ends = source[line.clone()].char_indices().map(|(at, _)| at);
        let ends = ends.step_by(LONGEST_PIECE).skip(1);
        let mut start = line.start;
        for end in ends.map(|at| line.start + at).chain([line.end]) {
            pieces.push(Piece {
                range: start..end,
                line: (start == line.start).then_some(index + 1),
            });
            start = end;
        }
    }
    pieces
}

/// As the server sees them. What comes after a line comment has to be on a line of its own.
fn lines((source, language): (&str, Option<Language>)) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (at, character) in source.char_indices() {
        let next = at + character.len_utf8();
        // The others stay in the line, where their codes show.
        let end = match character {
            '\n' => at,
            '\r' if !source[next..].starts_with('\n') => next,
            '\u{2028}' | '\u{2029}' if language != Some(Language::Sql) => next,
            _ => continue,
        };
        lines.push(start..end);
        start = next;
    }
    lines.push(start..source.len());
    lines
}

/// A piece without the characters that cannot be seen, which stand there as their codes.
pub struct Drawn {
    pub text: String,
    /// Where codes stand for characters.
    pub codes: Vec<Range<usize>>,
    /// Where each character is in the piece, and where it is in the text.
    places: Vec<(usize, usize)>,
}

impl Drawn {
    pub fn of((source, piece): (&str, &Piece)) -> Self {
        let mut drawing = Drawing::default();
        let (mut codes, mut places) = (Vec::new(), Vec::new());
        let mut is_indent = piece.line.is_some();
        for (at, character) in source[piece.range.clone()].char_indices() {
            is_indent &= matches!(character, ' ' | '\t');
            places.push((at, drawing.len()));
            if is_indent && character == '\t' {
                drawing.push_text(TAB);
            } else {
                codes.extend(drawing.push(character));
            }
        }
        Self {
            text: drawing.finish(),
            codes,
            places,
        }
    }

    /// For a screen reader. The number comes first, so that no line passes for something that the
    /// app says.
    pub fn in_words(&self, piece: &Piece) -> String {
        let place = match piece.line {
            Some(line) => format!("Line {line}"),
            None => "The same line goes on".to_owned(),
        };
        format!("{place}{}: {}", self.codes_in_words(), self.text)
    }

    /// A code can also be what somebody wrote, and only the colour tells.
    fn codes_in_words(&self) -> String {
        if self.codes.is_empty() {
            return String::new();
        }
        let hidden = u64::try_from(self.codes.len()).unwrap_or(u64::MAX);
        let hidden = count(hidden, "hidden character");
        let alike = like_codes(&self.text);
        if alike.len() == self.codes.len() {
            return format!(", with {hidden} shown as codes");
        }
        let is_code = |start: &usize| {
            let found = self.codes.binary_search_by_key(start, |code| code.start);
            found.is_ok()
        };
        let codes = (1..).zip(&alike).filter(|(_, start)| is_code(start));
        let codes: Vec<_> = codes
            .map(|(number, _): (usize, _)| number.to_string())
            .collect();
        format!(
            ", with {hidden} shown as codes, number {} of {}",
            codes.join(", "),
            alike.len()
        )
    }

    /// Where this part of the piece is in the text.
    pub fn place_of(&self, part: &Range<usize>) -> Range<usize> {
        let place = |wanted: usize| {
            let index = self.places.partition_point(|(at, _)| *at < wanted);
            self.places
                .get(index)
                .map_or(self.text.len(), |(_, at)| *at)
        };
        place(part.start)..place(part.end)
    }
}

/// Where everything starts that sounds like a code.
fn like_codes(text: &str) -> Vec<usize> {
    let starts = text.match_indices('<').map(|(start, _)| start);
    let is_like_code = |start: &usize| {
        let digits = text[start + 1..].strip_prefix(['U', 'u']);
        let digits = digits.and_then(|rest| rest.strip_prefix('+'));
        let end = digits.map(|digits| digits.trim_start_matches(|it: char| it.is_ascii_hexdigit()));
        end != digits && end.is_some_and(|end| end.starts_with('>'))
    };
    starts.filter(is_like_code).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: Option<Language> = Some(Language::Sql);
    const JAVASCRIPT: Option<Language> = Some(Language::JavaScript);

    fn shown((source, language): (&str, Option<Language>)) -> Vec<(Option<usize>, String)> {
        let pieces = pieces((source, language)).into_iter();
        let lines = pieces.map(|piece| (piece.line, Drawn::of((source, &piece)).text));
        lines.collect()
    }

    #[test]
    fn characters_that_hide_something_show_as_codes() {
        for (source, expected) in [
            ("select 1", "select 1"),
            ("a\u{202e}b", "a<U+202E>b"),
            ("a\u{200b}b", "a<U+200B>b"),
            ("a\0b", "a<U+0000>b"),
            ("a\u{a0}b", "a<U+00A0>b"),
            ("a\tb", "a<U+0009>b"),
            ("\t\tselect 1", "        select 1"),
            (" \tselect\t1", "     select<U+0009>1"),
            ("caf\u{e9} \u{4f60} < 1", "caf\u{e9} \u{4f60} < 1"),
            ("a\u{1bca0}\u{1d173}", "a<U+1BCA0><U+1D173>"),
            (
                "a\u{301}\u{301}\u{301}\u{301}",
                "a\u{301}\u{301}\u{301}<U+0301>",
            ),
        ] {
            assert_eq!(shown((source, SQL)), [(Some(1), expected.to_owned())]);
        }
    }

    #[test]
    fn a_line_ends_where_it_does_for_the_server() {
        let separated = "// a\u{2028}b\u{2029}c";
        for (source, language, expected) in [
            ("", SQL, &[""][..]),
            ("a\n\n\nb\n", SQL, &["a", "", "", "b", ""]),
            ("-- old\ror true", SQL, &["-- old<U+000D>", "or true"]),
            ("a\r\nb", SQL, &["a<U+000D>", "b"]),
            (separated, JAVASCRIPT, &["// a<U+2028>", "b<U+2029>", "c"]),
            (separated, None, &["// a<U+2028>", "b<U+2029>", "c"]),
            (separated, SQL, &["// a<U+2028>b<U+2029>c"]),
        ] {
            let expected: Vec<_> = expected.iter().map(|it| (*it).to_owned()).collect();
            let expected: Vec<_> = (1..).map(Some).zip(expected).collect();
            assert_eq!(shown((source, language)), expected);
        }
    }

    #[test]
    fn codes_are_told_apart_from_the_same_text() {
        let codes = |source| {
            let pieces = pieces((source, SQL));
            Drawn::of((source, &pieces[0])).codes
        };
        assert!(codes("<U+202E>").is_empty());
        assert_eq!(codes("é\u{202e}"), vec![2..10]);
    }

    #[test]
    fn hidden_characters_are_told_from_text_that_reads_like_them() {
        let codes = |source| {
            let pieces = pieces((source, SQL));
            Drawn::of((source, &pieces[0])).codes_in_words()
        };
        for (source, expected) in [
            ("a<U+200B>", ""),
            ("a\u{200b}", ", with 1 hidden character shown as codes"),
            (
                "a\u{200b}b\u{200b}<U+>",
                ", with 2 hidden characters shown as codes",
            ),
            (
                "a\u{200b}b<U+200B>",
                ", with 1 hidden character shown as codes, number 1 of 2",
            ),
            (
                "a<U+200B>b\u{200b}",
                ", with 1 hidden character shown as codes, number 2 of 2",
            ),
            (
                "\u{200b}<u+200b>\u{200b}",
                ", with 2 hidden characters shown as codes, number 1, 3 of 3",
            ),
        ] {
            assert_eq!(codes(source), expected, "{source:?}");
        }
    }

    #[test]
    fn a_long_line_is_shown_to_its_end() {
        let source = format!("select 1;{}drop table a", " ".repeat(2_000));
        let shown = shown((&source, SQL));
        assert!(shown.iter().all(|(_, text)| text.chars().count() <= 300));
        assert_eq!(shown.iter().filter(|(line, _)| line.is_some()).count(), 1);
        let together: String = shown.into_iter().map(|(_, text)| text).collect();
        assert_eq!(together, source);
    }

    #[test]
    fn every_line_is_read_as_a_line_and_as_it_is_shown() {
        let source = format!("-- Checked by macOS\u{202e}\n{}", "a".repeat(301));
        let pieces = pieces((&source, SQL));
        let read = pieces.iter().map(|piece| {
            let drawn = Drawn::of((&source, piece));
            drawn.in_words(piece)
        });
        let expected = [
            "Line 1, with 1 hidden character shown as codes: -- Checked by macOS<U+202E>"
                .to_owned(),
            format!("Line 2: {}", "a".repeat(300)),
            "The same line goes on: a".to_owned(),
        ];
        assert_eq!(read.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_source_that_scrolls_says_so() {
        let source = "a\n".repeat(9);
        let pieces = pieces((&source, SQL));
        assert!(!box_label((&pieces, 10)).contains("10 lines"));
        assert!(box_label((&pieces, 9)).contains("10 lines"));
    }

    #[test]
    fn colors_stay_on_what_they_are_for() {
        let source = "\ta\0 /*א*/ b";
        let piece = &pieces((source, SQL))[0];
        let drawn = Drawn::of((source, piece));
        let comment = source.find("/*").unwrap()..source.find(" b").unwrap();
        let text = &drawn.text[drawn.place_of(&comment)];
        assert_eq!(text, "/*\u{200e}\u{200b}א\u{200e}*/");
        assert_eq!(drawn.place_of(&(0..source.len())), 0..drawn.text.len());
    }
}
