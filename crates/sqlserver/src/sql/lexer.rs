use std::ops::Range;

/// `integration::statements` compares where statements end with real servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A keyword or a name without quotes.
    Word,
    /// `[name]` or `"name"`.
    Quoted,
    /// `@name` or `@@name`.
    Variable,
    Text,
    Number,
    Symbol(char),
    /// Something the server may read in another way than this does, so nothing after it is certain.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
}

impl Token {
    pub(crate) fn text<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.range.clone()).unwrap_or_default()
    }

    pub(crate) fn is(&self, source: &str, word: &str) -> bool {
        self.kind == Kind::Word && self.text(source).eq_ignore_ascii_case(word)
    }

    pub(crate) fn is_symbol(&self, symbol: char) -> bool {
        self.kind == Kind::Symbol(symbol)
    }
}

/// Without comments and space.
pub(crate) fn tokens(source: &str) -> Vec<Token> {
    let mut lexer = Lexer { source, at: 0 };
    let mut tokens = vec![];
    while let Some(token) = lexer.next() {
        tokens.push(token);
    }
    tokens
}

struct Lexer<'a> {
    source: &'a str,
    at: usize,
}

impl Lexer<'_> {
    fn next(&mut self) -> Option<Token> {
        let is_closed = self.skip_space();
        let start = self.at;
        let kind = match is_closed {
            true => self.token(self.peek()?),
            false => Kind::Unknown,
        };
        Some(Token {
            kind,
            range: start..self.at,
        })
    }

    fn rest(&self) -> &str {
        self.source.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn take_while(&mut self, wanted: impl Fn(char) -> bool) {
        let rest = self.rest();
        let end = rest.find(|character| !wanted(character));
        self.at += end.unwrap_or(rest.len());
    }

    /// False when a comment never ends. All of it is skipped then.
    fn skip_space(&mut self) -> bool {
        loop {
            self.take_while(is_space);
            if self.rest().starts_with("--") {
                self.take_while(|character| !matches!(character, '\n' | '\r'));
            } else if !self.rest().starts_with("/*") {
                return true;
            } else if !self.skip_comment() {
                return false;
            }
        }
    }

    /// Comments nest.
    fn skip_comment(&mut self) -> bool {
        let mut depth = 0_usize;
        loop {
            let rest = self.rest();
            if rest.starts_with("/*") {
                depth += 1;
                self.at += 2;
            } else if rest.starts_with("*/") {
                depth -= 1;
                self.at += 2;
            } else {
                match rest.chars().next() {
                    Some(character) => self.at += character.len_utf8(),
                    None => return false,
                }
            }
            if depth == 0 {
                return true;
            }
        }
    }

    fn token(&mut self, first: char) -> Kind {
        let second = self.rest().chars().nth(1);
        match first {
            '\'' => self.quoted(('\'', Kind::Text)),
            'n' | 'N' if second == Some('\'') => {
                self.at += 1;
                self.quoted(('\'', Kind::Text))
            }
            '"' => self.quoted(('"', Kind::Quoted)),
            '[' => self.quoted((']', Kind::Quoted)),
            '@' => self.name(Kind::Variable),
            '0'..='9' => self.number(),
            '.' | '$' if second.is_some_and(|second| second.is_ascii_digit()) => self.number(),
            // On its own it is an amount of money, and what follows another token.
            '$' if !second.is_some_and(is_name_part) => {
                self.at += 1;
                Kind::Unknown
            }
            _ if is_name_part(first) => self.name(Kind::Word),
            _ => {
                self.at += first.len_utf8();
                match is_symbol(first) {
                    true => Kind::Symbol(first),
                    false => Kind::Unknown,
                }
            }
        }
    }

    fn name(&mut self, kind: Kind) -> Kind {
        self.take_while(is_name_part);
        kind
    }

    /// The closing quote is written twice to mean itself.
    fn quoted(&mut self, (close, kind): (char, Kind)) -> Kind {
        self.at += 1;
        loop {
            self.take_while(|character| character != close);
            if self.peek().is_none() {
                return Kind::Unknown;
            }
            self.at += close.len_utf8();
            if self.peek() != Some(close) {
                return kind;
            }
            self.at += close.len_utf8();
        }
    }

    /// `1delete` is a number and a keyword to the server, and `0x1delete` is `0x1de` and a name.
    /// Nobody writes that by accident.
    fn number(&mut self) -> Kind {
        let digits = |character: char| character.is_ascii_digit();
        if self.rest().starts_with("0x") || self.rest().starts_with("0X") {
            self.at += 2;
            self.take_while(|character| character.is_ascii_hexdigit());
        } else {
            self.take_while(|character| character == '$');
            self.take_while(digits);
            if self.peek() == Some('.') {
                self.at += 1;
                self.take_while(digits);
            }
            if matches!(self.peek(), Some('e' | 'E')) {
                let has_sign = matches!(self.rest().as_bytes().get(1), Some(b'+' | b'-'));
                self.at += 1 + usize::from(has_sign);
                self.take_while(digits);
            }
        }
        match self.peek() {
            Some(next) if is_name_part(next) || next == '\\' => Kind::Unknown,
            _ => Kind::Number,
        }
    }
}

/// What the server takes for space outside quotes.
fn is_space(character: char) -> bool {
    matches!(
        character,
        ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

fn is_name_part(character: char) -> bool {
    matches!(character, '_' | '@' | '#' | '$') || character.is_alphanumeric()
}

/// Not `{`, because `{call …}` is a statement to some drivers, nor `\`, which joins lines.
fn is_symbol(character: char) -> bool {
    matches!(
        character,
        '(' | ')'
            | ','
            | '.'
            | ';'
            | ':'
            | '='
            | '<'
            | '>'
            | '!'
            | '+'
            | '-'
            | '*'
            | '/'
            | '%'
            | '&'
            | '|'
            | '^'
            | '~'
    )
}

#[cfg(test)]
mod tests {
    use proptest::prelude::proptest;

    use super::*;

    fn read(source: &str) -> Vec<(Kind, &str)> {
        let tokens = tokens(source);
        tokens
            .iter()
            .map(|token| (token.kind, token.text(source)))
            .collect()
    }

    /// The text after what would hide it, if this read it in another way than the server.
    #[test]
    fn what_hides_a_statement_and_what_does_not() {
        for (before, is_hidden) in [
            ("-- a\n", false),
            ("-- a\r", false),
            ("-- a\u{b}", true),
            ("-- a\u{85}", true),
            ("-- a\u{2028}", true),
            ("/* /* */ */", false),
            ("/* -- */", false),
            ("/* ' */", false),
            ("'a\\' ", false),
            ("'a''", true),
            ("\"a\"\"b\"", false),
            ("[a'] ", false),
            ("[a]]] ", false),
            ("[a[] ", false),
            ("[a]] ", true),
            ("N'a' ", false),
            ("'a' ", false),
            ("\u{a0}", false),
            ("\u{200b}", false),
            ("\u{3000}", false),
        ] {
            let source = format!("{before}delete t");
            let is_found = tokens(&source)
                .iter()
                .any(|token| token.is(&source, "delete"));
            assert_eq!(is_found, !is_hidden, "{source:?}");
        }
    }

    #[test]
    fn what_the_server_reads_in_another_way_is_unknown() {
        for source in [
            "1delete",
            "1edelete",
            "0x1delete",
            "0x1\\\n2",
            "£1",
            "$.delete",
            "€",
            "{call a}",
            "a\0b",
            "\u{feff}",
            "/* /* */",
            "'a",
            "[a",
            "\"a",
            "‘a’",
        ] {
            let read = read(source);
            assert!(
                read.iter().any(|(kind, _)| *kind == Kind::Unknown),
                "{source:?} {read:?}"
            );
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(
            read("@a @@b #c $action naïve N'x' n 1.5e-3 .5 $2 0xFF t.c"),
            [
                (Kind::Variable, "@a"),
                (Kind::Variable, "@@b"),
                (Kind::Word, "#c"),
                (Kind::Word, "$action"),
                (Kind::Word, "naïve"),
                (Kind::Text, "N'x'"),
                (Kind::Word, "n"),
                (Kind::Number, "1.5e-3"),
                (Kind::Number, ".5"),
                (Kind::Number, "$2"),
                (Kind::Number, "0xFF"),
                (Kind::Word, "t"),
                (Kind::Symbol('.'), "."),
                (Kind::Word, "c"),
            ]
        );
    }

    proptest! {
        #[test]
        fn tokens_follow_each_other(source in "[-/*'\"\\[\\]a1 .@\n;é]{0,40}") {
            let mut end = 0;
            for token in tokens(&source) {
                assert!(token.range.start >= end);
                assert!(source.get(token.range.clone()).is_some());
                end = token.range.end;
            }
            assert!(end <= source.len());
        }
    }
}
