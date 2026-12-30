//! Reads which name a database did not know out of the SQL that was sent.

use std::{iter::Peekable, str::CharIndices};

/// Counted from 1, as editors and people do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub line: usize,
    pub column: usize,
}

/// `None` when the offset is not in the source, which only a server that is wrong can cause.
pub(super) fn place((source, offset): (&str, usize)) -> Option<Place> {
    let before = source.get(..offset)?;
    let line = before.rsplit('\n').next()?;
    Some(Place {
        line: before.matches('\n').count() + 1,
        column: line.chars().count() + 1,
    })
}

/// The parts of the name that starts there, such as `public` and `orders`.
pub(super) fn name_at((source, offset): (&str, usize)) -> Vec<String> {
    let Some(rest) = source.get(offset..) else {
        return vec![];
    };
    let mut characters = rest.char_indices().peekable();
    let mut parts = vec![];
    while let Some(part) = part((rest, &mut characters)) {
        parts.push(part);
        if characters.next_if(|(_, next)| *next == '.').is_none() {
            break;
        }
    }
    parts
}

fn part((text, characters): (&str, &mut Peekable<CharIndices<'_>>)) -> Option<String> {
    if characters.next_if(|(_, next)| *next == '"').is_some() {
        return quoted((characters, '"'));
    }
    // As in SQL Server. No name in Postgres starts with it.
    if characters.next_if(|(_, next)| *next == '[').is_some() {
        return quoted((characters, ']'));
    }
    let (start, _) = *characters.peek()?;
    let in_name = |(_, next): &(usize, char)| next.is_alphanumeric() || matches!(next, '_' | '$');
    while characters.next_if(in_name).is_some() {}
    let end = characters.peek().map_or(text.len(), |(end, _)| *end);
    // Postgres reads a name without quotes like this.
    (start < end).then(|| text[start..end].to_lowercase())
}

/// Two of what ends it stand for one. `None` when it never ends.
fn quoted((characters, end): (&mut Peekable<CharIndices<'_>>, char)) -> Option<String> {
    let mut name = String::new();
    while let Some((_, next)) = characters.next() {
        if next == end && characters.next_if(|(_, after)| *after == end).is_none() {
            return Some(name);
        }
        name.push(next);
    }
    None
}
