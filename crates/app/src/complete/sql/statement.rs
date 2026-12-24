use std::{borrow::Cow, ops::Range};

use super::{
    query::DEEPEST,
    scan::{Ending, Kind, Token, Tokens, end_of_word},
};

/// The statement at the cursor, without its comments.
pub struct Statement<'a> {
    /// Ends where the dollar quotes around the statement do.
    pub text: &'a str,
    tokens: Vec<Token>,
    /// For each token, the position of the parenthesis around it.
    inside: Vec<Option<usize>>,
    /// For each parenthesis that opens, where it closes. For other tokens their own position.
    closes: Vec<usize>,
}

/// Words that start a statement on a line of its own, also when the one before has no `;`.
const STARTS: &[&str] = &["select", "insert", "update", "delete", "with"];
/// Statements that can go on with one of those words.
const LEADS: &[&str] = &["with", "insert", "create", "explain", "merge"];
/// What they go on with.
const QUERIES: &[&str] = &["select", "update", "delete", "values"];
/// Words that such a word belongs to when it follows them.
const GOES_ON: &[&str] = &[
    "union",
    "all",
    "distinct",
    "except",
    "intersect",
    "as",
    "explain",
    "analyze",
    "verbose",
    "do",
    "for",
    "key",
    "on",
    "then",
    "or",
    "before",
    "after",
    "grant",
    "revoke",
    "begin",
    "atomic",
];

/// What there is at the cursor.
enum Found {
    Statement(Vec<Token>),
    /// The body of a function, which has statements of its own.
    Body(Range<usize>),
    Comment,
}

impl<'a> Statement<'a> {
    /// `None` inside a comment or a character, and in more bodies inside each other than anybody
    /// writes.
    pub fn at(text: &'a str, cursor: usize) -> Option<Self> {
        if !text.is_char_boundary(cursor) {
            return None;
        }
        let mut range = 0..text.len();
        for _ in 0..DEEPEST {
            let text = &text[..range.end];
            match find((text, range.start), cursor) {
                Found::Statement(tokens) => return Some(Self::new(text, tokens)),
                Found::Body(body) => range = body,
                Found::Comment => return None,
            }
        }
        None
    }

    fn new(text: &'a str, tokens: Vec<Token>) -> Self {
        let mut open = Vec::new();
        let mut closes: Vec<_> = (0..tokens.len()).collect();
        let mut inside = Vec::with_capacity(tokens.len());
        for (position, token) in tokens.iter().enumerate() {
            if token.kind == Kind::Close
                && let Some(opened) = open.last()
            {
                let opened: usize = *opened;
                closes[opened] = position;
                inside.push(Some(opened));
                open.pop();
                continue;
            }
            inside.push(open.last().copied());
            if token.kind == Kind::Open {
                open.push(position);
            }
        }
        for opened in open {
            closes[opened] = tokens.len();
        }
        Self {
            text,
            tokens,
            inside,
            closes,
        }
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn token(&self, position: usize) -> Option<&Token> {
        self.tokens.get(position)
    }

    pub fn is(&self, position: usize, kind: Kind) -> bool {
        self.token(position).is_some_and(|token| token.kind == kind)
    }

    pub fn source(&self, position: usize) -> &'a str {
        self.token(position)
            .map_or("", |token| &self.text[token.range.clone()])
    }

    /// The word in this list, which is in lower case.
    pub fn one_of(&self, position: usize, words: &[&'static str]) -> Option<&'static str> {
        if !self.is(position, Kind::Word) {
            return None;
        }
        let source = self.source(position);
        words
            .iter()
            .find(|word| word.eq_ignore_ascii_case(source))
            .copied()
    }

    /// The name as the server reads it.
    pub fn name(&self, position: usize) -> Option<Cow<'a, str>> {
        let source = self.source(position);
        match self.token(position)?.kind {
            Kind::Word if source.bytes().any(|byte| byte.is_ascii_uppercase()) => {
                Some(source.to_ascii_lowercase().into())
            }
            Kind::Word => Some(source.into()),
            Kind::QuotedName => Some(unquoted(source, '"')),
            Kind::Text
            | Kind::DollarText { .. }
            | Kind::Number
            | Kind::Comment
            | Kind::Open
            | Kind::Close
            | Kind::Comma
            | Kind::Dot
            | Kind::Semicolon
            | Kind::Operator => None,
        }
    }

    /// The parentheses around the place in front of this token, from the outermost.
    pub fn around(&self, position: usize) -> Vec<usize> {
        let innermost = match self.inside.get(position) {
            Some(inside) => *inside,
            None => (0..self.len())
                .rev()
                .find(|opened| self.is(*opened, Kind::Open) && self.closes[*opened] == self.len()),
        };
        let mut around: Vec<_> =
            std::iter::successors(innermost, |opened| self.inside[*opened]).collect();
        around.reverse();
        around
    }

    /// The tokens between a parenthesis and the one that closes it.
    pub fn content(&self, opened: usize) -> Range<usize> {
        opened + 1..self.closes[opened]
    }

    /// Past the token, or past everything up to where it closes.
    pub fn after(&self, position: usize) -> usize {
        self.closes.get(position).unwrap_or(&position) + 1
    }

    /// The tokens in this range that are not in further parentheses. Those that open are there.
    pub fn top_level(&self, range: Range<usize>) -> impl Iterator<Item = usize> + use<'_, 'a> {
        std::iter::successors(Some(range.start), |position| Some(self.after(*position)))
            .take_while(move |position| *position < range.end)
    }
}

fn find((text, start): (&str, usize), cursor: usize) -> Found {
    let mut read = Before::default();
    let mut left = Tokens::within(text, start..text.len());
    while let Some(mut token) = left.next() {
        if token.is_quoted() && token.takes_in(cursor) && is_left_open(text, (&token, cursor)) {
            // What follows was there before somebody typed the quote.
            token.ending = Ending::Missing;
            token.range.end = end_of_word(text, cursor);
            left.go_back(token.range.end);
        }
        let can_be_new = match read.depth {
            0 => true,
            _ => token.range.start >= cursor && read.is_after_blank_line(text, &token),
        };
        let is_new = can_be_new && read.is_ended_by(text, &token);
        match token.kind {
            Kind::Comment if token.takes_in(cursor) => return Found::Comment,
            Kind::Comment => continue,
            Kind::DollarText { delimiter } if token.takes_in(cursor) => {
                let body = body_of(&token, delimiter);
                if (body.start..=body.end).contains(&cursor) {
                    return Found::Body(body);
                }
            }
            Kind::Semicolon if token.range.end <= cursor => {
                read = Before::default();
                continue;
            }
            Kind::Semicolon => break,
            Kind::Word if is_new && token.range.start >= cursor => break,
            Kind::Word if is_new => read = Before::default(),
            Kind::Word
            | Kind::QuotedName
            | Kind::Text
            | Kind::DollarText { .. }
            | Kind::Number
            | Kind::Open
            | Kind::Close
            | Kind::Comma
            | Kind::Dot
            | Kind::Operator => {}
        }
        read.push(text, token);
    }
    Found::Statement(read.tokens)
}

/// Whether the quote that seems to close it opens the next one: then there is one too many.
fn is_left_open(text: &str, (token, cursor): (&Token, usize)) -> bool {
    let unfinished = |start: usize| {
        let mut rest = Tokens::within(text, start..text.len());
        rest.find(|it| it.is_quoted() && it.ending == Ending::Missing)
    };
    if token.ending == Ending::Missing {
        return true;
    }
    match unfinished(token.range.end) {
        Some(last) if last.kind == token.kind => true,
        Some(_) => unfinished(end_of_word(text, cursor)).is_none(),
        None => false,
    }
}

/// What stands between `$$` and `$$`.
fn body_of(token: &Token, delimiter: usize) -> Range<usize> {
    let end = match token.ending {
        Ending::Closed => token.range.end - delimiter,
        Ending::Missing => token.range.end,
    };
    token.range.start + delimiter..end
}

/// Without the quotes around it, and with one for every two inside.
pub fn unquoted(source: &str, quote: char) -> Cow<'_, str> {
    let inner = source.strip_prefix(quote).unwrap_or(source);
    let inner = inner.strip_suffix(quote).unwrap_or(inner);
    if inner.contains(quote) {
        let one = quote.to_string();
        inner.replace(&one.repeat(2), &one).into()
    } else {
        inner.into()
    }
}

fn gap<'a>((text, last): (&'a str, &Token), token: &Token) -> &'a str {
    &text[last.range.end..token.range.start]
}

/// The tokens of a statement up to some place.
#[derive(Default)]
struct Before {
    tokens: Vec<Token>,
    /// How many parentheses are open.
    depth: usize,
    /// After a word such as `insert` or `with`, whether the query that it leads to has started.
    has_query: bool,
}

impl Before {
    fn push(&mut self, text: &str, token: Token) {
        match token.kind {
            Kind::Open => self.depth += 1,
            Kind::Close => self.depth = self.depth.saturating_sub(1),
            Kind::Word if self.depth == 0 && !self.tokens.is_empty() => {
                self.has_query |= is_one_of((text, &token), QUERIES);
            }
            Kind::Word
            | Kind::QuotedName
            | Kind::Text
            | Kind::DollarText { .. }
            | Kind::Number
            | Kind::Comment
            | Kind::Comma
            | Kind::Dot
            | Kind::Semicolon
            | Kind::Operator => {}
        }
        self.tokens.push(token);
    }

    /// Whoever opened a parenthesis has not closed it yet.
    fn is_after_blank_line(&self, text: &str, token: &Token) -> bool {
        let last = self.tokens.last();
        last.is_some_and(|last| gap((text, last), token).matches('\n').count() > 1)
    }

    /// Whether another statement starts here, although this one has no `;`.
    fn is_ended_by(&self, text: &str, token: &Token) -> bool {
        let (Some(first), Some(last)) = (self.tokens.first(), self.tokens.last()) else {
            return false;
        };
        is_one_of((text, token), STARTS)
            && gap((text, last), token).contains('\n')
            && !is_one_of((text, last), GOES_ON)
            && (!is_one_of((text, first), LEADS) || self.has_query)
    }
}

fn is_one_of((text, token): (&str, &Token), words: &[&str]) -> bool {
    let source = &text[token.range.clone()];
    token.kind == Kind::Word && words.iter().any(|it| it.eq_ignore_ascii_case(source))
}
