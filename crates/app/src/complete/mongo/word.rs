use std::ops::Range;

use super::scan::{At, Before, Open, TextEnd, TextRole, is_name, text_end};

/// What is being typed.
pub struct Word<'a> {
    pub typed: &'a str,
    /// The part of the text that goes away.
    pub replaces: Range<usize>,
    pub quoted: Option<Quoted<'a>>,
    /// It is where the name of a field in an object goes.
    pub can_be_key: bool,
    /// It has its parentheses already.
    pub is_called: bool,
    open: Vec<Open>,
}

/// The text around the cursor.
#[derive(Clone)]
pub struct Quoted<'a> {
    pub quote: char,
    role: TextRole,
    /// All of it, up to the next quote, which can also belong to something else. Take care
    /// with it.
    pub whole: Option<&'a str>,
    /// Whether its last quote is missing.
    pub is_open: bool,
}

/// The text in front of the cursor, closed in such a way that it can be parsed.
pub struct Repaired {
    pub text: String,
    /// What stands for the word.
    pub place: Range<usize>,
}

impl<'a> Word<'a> {
    /// `None` where nothing can be suggested.
    pub fn find(text: &'a str, cursor: usize) -> Option<Self> {
        let Before { open, at, .. } = Before::find(text, cursor);
        match at {
            At::Elsewhere => None,
            At::Code => Self::in_code(text, (cursor, open)),
            At::Text { start, role } => Self::in_quotes(text, (cursor, open), (start, role)),
        }
    }

    fn in_code(text: &'a str, (cursor, open): (usize, Vec<Open>)) -> Option<Self> {
        let before = &text[..cursor];
        let start = before.trim_end_matches(is_name).len();
        let path = before.trim_end_matches(|it| is_name(it) || it == '.').len();
        // A path without its quotes, as in `{ shipping.ci`
        let is_path = path < start && Before::find(text, path).is_key(text);
        let start = if is_path { path } else { start };
        let typed = &before[start..];
        if typed.starts_with(|first: char| first.is_ascii_digit() || first == '.') {
            return None;
        }
        let can_be_key = Before::find(text, start).is_key(text);
        let end = end_of_name(text, cursor);
        Some(Self {
            typed,
            replaces: start..end,
            quoted: None,
            can_be_key,
            is_called: text[end..].trim_start().starts_with('('),
            open,
        })
    }

    fn in_quotes(
        text: &'a str,
        (cursor, open): (usize, Vec<Open>),
        (start, role): (usize, TextRole),
    ) -> Option<Self> {
        let quote = text[start..].chars().next()?;
        let inside = start + quote.len_utf8();
        let end = end_of_name(text, cursor);
        let (whole, is_open) = match text_end(text, start) {
            TextEnd::Closed(end) => (Some(&text[inside..end - quote.len_utf8()]), false),
            TextEnd::Broken(_) | TextEnd::Missing => (None, true),
        };
        Some(Self {
            typed: &text[inside..cursor],
            replaces: inside..end,
            quoted: Some(Quoted {
                quote,
                role,
                whole,
                is_open,
            }),
            can_be_key: role == TextRole::Key,
            is_called: false,
            open,
        })
    }

    /// Where the part ends that goes away. In a text also what is behind the cursor, but only when
    /// all of it is a name. In any other case it can be a part of the script, and nothing may
    /// delete that.
    pub fn end(&self) -> usize {
        let whole = self.quoted.as_ref().and_then(|quoted| quoted.whole);
        whole.map_or(self.replaces.end, |whole| self.replaces.start + whole.len())
    }

    pub fn repair(&self, text: &str) -> Repaired {
        let (start, word, end) = match &self.quoted {
            None => (self.replaces.start, "x".to_owned(), ""),
            Some(quoted) => (
                self.replaces.start - quoted.quote.len_utf8(),
                format!("{0}x{0}", quoted.quote),
                match quoted.role {
                    TextRole::Key => ": 0",
                    TextRole::Value => "",
                },
            ),
        };
        let mut repaired = text[..start].to_owned();
        repaired.push_str(&word);
        let place = start..repaired.len();
        repaired.push_str(end);
        for open in self.open.iter().rev() {
            repaired.push_str(match open {
                Open::Parenthesis => ")",
                Open::Condition => ");",
                Open::Bracket => "]",
                Open::Object => "}",
                Open::Block => ";}",
                Open::Substitution => "}`",
            });
        }
        Repaired {
            text: repaired,
            place,
        }
    }
}

/// Where the names end that something with dots takes the place of, from the end of the first.
/// `None` when more would be left of them than a call, which would change what is accepted.
pub fn end_of_path(text: &str, end: usize, is_member: impl Fn(&str) -> bool) -> Option<usize> {
    let mut end = end;
    while let Some(next) = text[end..].trim_start().strip_prefix('.') {
        let start = text.len() - next.len();
        let after = end_of_name(text, start);
        let is_called = text[after..].trim_start().starts_with('(');
        // Not into the dots of `...others`
        if after == start || is_called || is_member(&text[start..after]) {
            break;
        }
        end = after;
    }
    let rest = &text[end..];
    let goes_on = rest.starts_with(['[', '(', '"', '\'', '`']) || rest.starts_with("?.");
    let last = text[..end].trim_end_matches(is_name).len();
    (!goes_on && &text[last..end] != "new").then_some(end)
}

/// Whether it can only be the name or the path of a field, and not a part of the script.
pub fn is_path(text: &str) -> bool {
    text.chars()
        .all(|it| is_name(it) || matches!(it, '.' | '-'))
}

fn end_of_name(text: &str, cursor: usize) -> usize {
    let rest = &text[cursor..];
    cursor + rest.find(|it| !is_name(it)).unwrap_or(rest.len())
}
