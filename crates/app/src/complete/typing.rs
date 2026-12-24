//! When the list shows by itself.

use super::{Suggestion, SuggestionKind};

/// Where the text and its cursor were the last time anybody looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Of the whole text, in bytes.
    pub length: usize,
    pub cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Typed(char),
    Erased,
    /// Such as a paste, or an undo.
    Other,
}

/// Why the list may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Asked,
    Typed(char),
    /// It was there already.
    Stays,
}

/// `last` is the character in front of the cursor now.
pub fn edit(before: Seen, after: Seen, last: Option<char>) -> Edit {
    let added = last.map_or(0, char::len_utf8);
    let grown = after.length.checked_sub(before.length);
    // The editor adds the second quote or parenthesis itself.
    let has_grown = grown.is_some_and(|grown| grown == added || grown == 2 * added);
    match last {
        Some(last) if has_grown && after.cursor == before.cursor + added => Edit::Typed(last),
        _ if grown.is_none() && after.cursor <= before.cursor => Edit::Erased,
        _ => Edit::Other,
    }
}

/// Where a space or a quote is not enough, a letter is.
pub fn shows(reason: Reason, found: &[Suggestion], text: &str) -> bool {
    let Some(first) = found.first() else {
        return false;
    };
    let typed = &text[first.inserts.replaces.clone()];
    let is_written = typed.eq_ignore_ascii_case(&first.inserts.text);
    // After `from`, `on`, or `status = `
    let is_specific = matches!(first.kind, SuggestionKind::Answer | SuggestionKind::Table);
    match reason {
        Reason::Asked => true,
        Reason::Typed('.') => true,
        Reason::Typed(last) if last.is_alphanumeric() || last == '_' => !is_written,
        // Such as `$match`, but not the start of `$1`
        Reason::Typed('$') if typed.contains('$') => !is_written,
        Reason::Typed(_) => is_specific && !is_written,
        Reason::Stays => !typed.is_empty() && !is_written,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::complete::Insertion;

    #[test]
    fn tells_typing_from_other_edits() {
        let seen = |length, cursor| Seen { length, cursor };
        for (before, after, last, expected) in [
            (seen(3, 3), seen(4, 4), Some('a'), Edit::Typed('a')),
            (seen(3, 1), seen(5, 3), Some('é'), Edit::Typed('é')),
            (seen(3, 3), seen(5, 4), Some('('), Edit::Typed('(')),
            (seen(3, 3), seen(9, 9), Some('a'), Edit::Other),
            (seen(3, 3), seen(6, 4), Some('a'), Edit::Other),
            (seen(3, 3), seen(2, 2), Some('a'), Edit::Erased),
            (seen(3, 0), seen(2, 0), None, Edit::Erased),
            (seen(9, 1), seen(3, 3), Some('a'), Edit::Other),
        ] {
            assert_eq!(edit(before, after, last), expected, "{before:?} {after:?}");
        }
    }

    #[test]
    fn shows_by_itself_only_when_it_helps() {
        let suggestion = |kind, text: &str, typed: usize| Suggestion {
            kind,
            label: text.to_owned(),
            matched: vec![],
            detail: String::new(),
            inserts: Insertion {
                replaces: 0..typed,
                text: text.to_owned(),
                cursor: text.len(),
            },
            subject: None,
        };
        use SuggestionKind::{Answer, Column, Keyword, Table};
        for (reason, kind, typed, expected) in [
            (Reason::Typed('s'), Column, "s", true),
            (Reason::Typed('s'), Column, "status", false),
            (Reason::Typed('M'), Keyword, "STATUS", false),
            (Reason::Typed('$'), Keyword, "$", true),
            (Reason::Typed('$'), Column, "", false),
            (Reason::Typed('.'), Column, "", true),
            (Reason::Typed(' '), Column, "", false),
            (Reason::Typed(' '), Table, "", true),
            (Reason::Typed(' '), Answer, "", true),
            (Reason::Typed('\''), Answer, "'", true),
            (Reason::Stays, Column, "s", true),
            (Reason::Stays, Column, "", false),
            (Reason::Asked, Column, "", true),
            (Reason::Asked, Column, "status", true),
        ] {
            let found = [suggestion(kind, "status", typed.len())];
            assert_eq!(shows(reason, &found, typed), expected, "{reason:?} {typed}");
        }
        assert!(!shows(Reason::Asked, &[], ""));
    }
}
