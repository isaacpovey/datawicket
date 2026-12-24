use std::ops::Range;

use super::{
    offer::Offer,
    scan::{Ending, Kind, Token, Tokens, end_of_word},
    statement::Statement,
};

/// What is being typed.
pub struct WordAtCursor {
    /// Without a quote in front.
    pub typed: String,
    pub replaces: Range<usize>,
    /// Up to the next quote, which can also belong to something else. Take care with it.
    pub quoted: Option<Range<usize>>,
    /// Among the tokens, or where it would be.
    pub position: usize,
    pub is_text: bool,
    /// It has its parentheses already.
    pub is_called: bool,
}

impl WordAtCursor {
    /// `None` where no name can be.
    pub fn find(statement: &Statement<'_>, cursor: usize) -> Option<Self> {
        let text = statement.text;
        let tokens = (0..statement.len()).filter_map(|it| Some((it, statement.token(it)?)));
        let mut near = tokens.skip_while(|(_, token)| token.range.end < cursor);
        let is_called = |next| statement.source(next) == "(";
        let new_word = |position| Self {
            typed: String::new(),
            replaces: cursor..cursor,
            quoted: None,
            position,
            is_text: false,
            is_called: is_called(position),
        };
        let Some((position, token)) = near.next() else {
            return Some(new_word(statement.len()));
        };
        if token.range.start >= cursor {
            return Some(new_word(position));
        }
        match token.kind {
            Kind::Word => Some(Self {
                typed: text[token.range.start..cursor].to_owned(),
                replaces: token.range.clone(),
                quoted: None,
                position,
                is_text: false,
                is_called: is_called(position + 1),
            }),
            Kind::Text | Kind::QuotedName if !token.takes_in(cursor) => None,
            Kind::Text => Self::in_quotes((text, token), (cursor, position), '\''),
            Kind::QuotedName => Some(Self {
                is_called: is_called(position + 1),
                ..Self::in_quotes((text, token), (cursor, position), '"')?
            }),
            Kind::Number | Kind::Comment | Kind::DollarText { .. } => None,
            Kind::Open
            | Kind::Close
            | Kind::Comma
            | Kind::Dot
            | Kind::Semicolon
            | Kind::Operator => Some(new_word(position + 1)),
        }
    }

    /// Also what is behind the cursor, but only when all of it is a name that fits here. In any
    /// other case it can be a part of the statement, and nothing may delete that.
    pub fn whole_name(self, offers: &[Offer<'_>], text: &str) -> Self {
        let whole = self.quoted.clone().filter(|whole| {
            let source = &text[whole.clone()];
            offers.iter().any(|offer| offer.is_written(source))
        });
        Self {
            replaces: whole.unwrap_or(self.replaces),
            ..self
        }
    }

    fn in_quotes(
        (text, token): (&str, &Token),
        (cursor, position): (usize, usize),
        quote: char,
    ) -> Option<Self> {
        let start = token.range.start;
        let word = end_of_word(text, cursor);
        let end = match text[word..].starts_with(quote) {
            true => word + 1,
            false => word,
        };
        // The statement may have it end sooner.
        let whole = Tokens::within(text, start..text.len()).next();
        let whole = whole.filter(|whole| whole.ending == Ending::Closed);
        // `e'` can start a text too.
        let (_, typed) = text[start..cursor].split_once(quote)?;
        Some(Self {
            typed: typed.replace(&quote.to_string().repeat(2), &quote.to_string()),
            replaces: start..end,
            quoted: whole.map(|whole| whole.range),
            position,
            is_text: token.kind == Kind::Text,
            is_called: false,
        })
    }
}
