//! Splits SQL into tokens. Never fails: what is not finished ends with the text.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    QuotedName,
    Text,
    /// `$$ … $$`, often the body of a function.
    DollarText {
        delimiter: usize,
    },
    Number,
    Comment,
    Open,
    Close,
    Comma,
    Dot,
    Semicolon,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
    pub ending: Ending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Closed,
    /// The text ended first.
    Missing,
}

impl Token {
    pub fn is_quoted(&self) -> bool {
        matches!(self.kind, Kind::QuotedName | Kind::Text)
    }

    /// Whether what is typed at the cursor becomes a part of this token.
    pub fn takes_in(&self, cursor: usize) -> bool {
        let is_after = self.range.start < cursor;
        let goes_on = match self.kind {
            Kind::Word | Kind::Number => true,
            Kind::QuotedName
            | Kind::Text
            | Kind::DollarText { .. }
            | Kind::Comment
            | Kind::Open
            | Kind::Close
            | Kind::Comma
            | Kind::Dot
            | Kind::Semicolon
            | Kind::Operator => self.ending == Ending::Missing,
        };
        is_after && (cursor < self.range.end || goes_on && cursor == self.range.end)
    }
}

/// Where the word around the cursor ends.
pub fn end_of_word(text: &str, cursor: usize) -> usize {
    cursor + length_while(&text[cursor..], goes_on_in_word)
}

/// The tokens in one part of the text.
pub struct Tokens<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Tokens<'a> {
    pub fn within(text: &'a str, range: Range<usize>) -> Self {
        Self {
            text: &text[..range.end],
            at: range.start,
        }
    }

    pub fn go_back(&mut self, at: usize) {
        self.at = at;
    }
}

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let rest = &self.text[self.at..];
        let trimmed = rest.trim_start();
        let start = self.at + rest.len() - trimmed.len();
        let first = trimmed.chars().next()?;
        let (kind, length) = read(trimmed, first);
        let (length, ending) = match length {
            Some(length) => (length, Ending::Closed),
            None => (trimmed.len(), Ending::Missing),
        };
        self.at = start + length;
        Some(Token {
            kind,
            range: start..self.at,
            ending,
        })
    }
}

/// The length is `None` when the end is missing.
fn read(text: &str, first: char) -> (Kind, Option<usize>) {
    let next = text[first.len_utf8()..].chars().next();
    match (first, next) {
        ('-', Some('-')) => (Kind::Comment, text.find('\n').map(|end| end + 1)),
        ('/', Some('*')) => (Kind::Comment, block_comment(text)),
        ('\'', _) => (Kind::Text, quoted(text, '\'')),
        ('e' | 'E', Some('\'')) => (Kind::Text, escaped_text(text)),
        ('"', _) => (Kind::QuotedName, quoted(text, '"')),
        ('$', _) => dollar_text(text),
        ('(' | '[', _) => (Kind::Open, Some(1)),
        (')' | ']', _) => (Kind::Close, Some(1)),
        (',', _) => (Kind::Comma, Some(1)),
        (';', _) => (Kind::Semicolon, Some(1)),
        ('.', Some('0'..='9')) | ('0'..='9', _) => (Kind::Number, Some(number(text))),
        ('.', _) => (Kind::Dot, Some(1)),
        _ if starts_word(first) => (Kind::Word, Some(length_while(text, goes_on_in_word))),
        _ => (Kind::Operator, Some(operator(text).max(first.len_utf8()))),
    }
}

fn starts_word(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '_' || !character.is_ascii()
}

fn goes_on_in_word(character: char) -> bool {
    starts_word(character) || character.is_ascii_digit() || character == '$'
}

fn length_while(text: &str, is_in: impl Fn(char) -> bool) -> usize {
    text.find(|character| !is_in(character))
        .unwrap_or(text.len())
}

fn number(text: &str) -> usize {
    length_while(text, |it| it.is_ascii_alphanumeric() || it == '.')
}

fn operator(text: &str) -> usize {
    let length = length_while(text, |it| "+-*/<>=~!@#%^&|`?:".contains(it));
    let comments = ["--", "/*"].into_iter();
    let comment = comments.filter_map(|it| text[..length].find(it)).min();
    comment.unwrap_or(length)
}

/// A doubled quote stands for one inside.
fn quoted(text: &str, quote: char) -> Option<usize> {
    let mut quotes = text.match_indices(quote).skip(1).map(|(at, _)| at);
    while let Some(at) = quotes.next() {
        if !text[at + 1..].starts_with(quote) {
            return Some(at + 1);
        }
        quotes.next();
    }
    None
}

/// `e'it\'s'`
fn escaped_text(text: &str) -> Option<usize> {
    let mut characters = text.char_indices().skip(2).peekable();
    while let Some((at, character)) = characters.next() {
        match (character, characters.peek()) {
            ('\\', _) | ('\'', Some((_, '\''))) => characters.next(),
            ('\'', _) => return Some(at + 1),
            _ => None,
        };
    }
    None
}

fn block_comment(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut at = 0;
    loop {
        let mark = text[at..].find(['*', '/'])?;
        at += mark;
        if text[at..].starts_with("/*") {
            depth += 1;
            at += 2;
        } else if text[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
        } else {
            at += 1;
        }
        if depth == 0 {
            return Some(at);
        }
    }
}

/// `$1` is a parameter instead.
fn dollar_text(text: &str) -> (Kind, Option<usize>) {
    let tag = 1 + length_while(&text[1..], |it| goes_on_in_word(it) && it != '$');
    let is_parameter = text[1..].starts_with(|it: char| it.is_ascii_digit());
    if is_parameter || !text[tag..].starts_with('$') {
        return (Kind::Number, Some(tag));
    }
    let delimiter = tag + 1;
    let end = text[delimiter..].find(&text[..delimiter]);
    let length = end.map(|end| end + 2 * delimiter);
    (Kind::DollarText { delimiter }, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<(Kind, &str)> {
        Tokens::within(text, 0..text.len())
            .map(|token| (token.kind, &text[token.range]))
            .collect()
    }

    #[test]
    fn splits_into_tokens() {
        use Kind::{
            Close, Comma, Comment, Dot, Number, Open, Operator, QuotedName, Semicolon, Text, Word,
        };
        for (text, expected) in [
            (
                "o.id, 1",
                vec![
                    (Word, "o"),
                    (Dot, "."),
                    (Word, "id"),
                    (Comma, ","),
                    (Number, "1"),
                ],
            ),
            (
                "(a);",
                vec![(Open, "("), (Word, "a"), (Close, ")"), (Semicolon, ";")],
            ),
            ("'it''s' x", vec![(Text, "'it''s'"), (Word, "x")]),
            ("e'it\\'s' x", vec![(Text, "e'it\\'s'"), (Word, "x")]),
            ("\"a\"\"b\"c", vec![(QuotedName, "\"a\"\"b\""), (Word, "c")]),
            (
                "a<>-1--b",
                vec![
                    (Word, "a"),
                    (Operator, "<>-"),
                    (Number, "1"),
                    (Comment, "--b"),
                ],
            ),
        ] {
            assert_eq!(tokens(text), expected, "{text}");
        }
    }

    #[test]
    fn splits_comments_dollar_text_and_what_is_not_ascii() {
        use Kind::{Comment, DollarText, Number, Operator, Word};
        for (text, expected) in [
            (
                "/* a /* b */ */c",
                vec![(Comment, "/* a /* b */ */"), (Word, "c")],
            ),
            (
                "$1 $$a$b$$",
                vec![(Number, "$1"), (DollarText { delimiter: 2 }, "$$a$b$$")],
            ),
            (
                "$f$ $$ $f$",
                vec![(DollarText { delimiter: 3 }, "$f$ $$ $f$")],
            ),
            (
                "straße=.5e3",
                vec![(Word, "straße"), (Operator, "="), (Number, ".5e3")],
            ),
            (
                "a::text",
                vec![(Word, "a"), (Operator, "::"), (Word, "text")],
            ),
            ("\\ §", vec![(Operator, "\\"), (Word, "§")]),
            ("*/*x*/", vec![(Operator, "*"), (Comment, "/*x*/")]),
        ] {
            assert_eq!(tokens(text), expected, "{text}");
        }
    }

    #[test]
    fn what_is_not_finished_ends_with_the_text() {
        for text in [
            "'a''", "e'a\\'", "\"a", "$$ a $", "$a$ $$", "/* /* */", "-- a",
        ] {
            let found: Vec<_> = Tokens::within(text, 0..text.len()).collect();
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].range, 0..text.len(), "{text}");
            assert_eq!(found[0].ending, Ending::Missing, "{text}");
        }
    }
}
