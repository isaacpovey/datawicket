// Adapted from dbflux crates/dbflux_js/src/scan.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use crate::lexing::{is_line_end, is_space};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanOutcome {
    /// Nothing was found that calls one of the methods.
    ProvenSafe,
    /// It names one of them, or does something that could reach one without naming it.
    MayExceed,
}

/// Ways to turn text into code, or to reach a property without writing its name.
const INDIRECT_WORDS: &[&str] = &[
    "Function",
    "Proxy",
    "Reflect",
    "__lookupGetter__",
    "__proto__",
    "constructor",
    "eval",
    "getOwnPropertyDescriptor",
    "getOwnPropertyDescriptors",
    "getPrototypeOf",
    "import",
    "parse",
    "prototype",
    "setPrototypeOf",
    "with",
];

/// Guesses whether a script could call any of `method_names`, without running it.
///
/// A hint to show before a run, never a reason to skip a check. It looks for words in the text,
/// so it flags harmless scripts too, and it cannot rule out that a script finds a way to
/// reach a method without any of the words. The host has to check every call it gets.
///
/// It says nothing about what is inside an argument, which a script can build from pieces.
/// To catch those, list the method that takes the argument.
pub fn static_scan(source: &str, method_names: &[&str]) -> ScanOutcome {
    // An escape in a string can split a name: 'd\elete' is 'delete'
    let unescaped = source.replace('\\', "");
    let names_one = method_names
        .iter()
        .chain(INDIRECT_WORDS)
        .any(|word| contains_word(source, word) || contains_word(&unescaped, word));
    if names_one || has_coded_escape(source) || has_computed_name(source) {
        ScanOutcome::MayExceed
    } else {
        ScanOutcome::ProvenSafe
    }
}

fn contains_word(source: &str, word: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    source.match_indices(word).any(|(start, _)| {
        let end = start + word.len();
        !source[..start].ends_with(is_part) && !source[end..].starts_with(is_part)
    })
}

/// An escape that can stand for a letter, or for nothing, as at the end of a line.
fn has_coded_escape(source: &str) -> bool {
    source.match_indices('\\').any(|(index, _)| {
        source[index + 1..].starts_with(|c: char| {
            matches!(c, 'u' | 'x' | '\n' | '\r' | '\u{2028}' | '\u{2029}') || c.is_ascii_digit()
        })
    })
}

/// `object[name]` or `{ [name]: … }`, where the scan cannot see what `name` is.
fn has_computed_name(source: &str) -> bool {
    let has_computed_member = source
        .match_indices('[')
        .any(|(index, _)| !starts_array(&source[..index]) && !is_written_out(&source[index + 1..]));
    let has_computed_key = source.match_indices(']').any(|(index, _)| {
        let after = source[index + 1..].trim_start_matches(is_space);
        // The last three can start a comment that comes before the colon
        after.starts_with([':', '/', '<', '-'])
    });
    has_computed_member || has_computed_key
}

/// Whether a `[` after this text starts an array and not a property name.
fn starts_array(before: &str) -> bool {
    const BEFORE_AN_ARRAY: &str = "(,=:[{;?&|!~+-*%^<>";
    let code = before.trim_end_matches(is_space);
    let gap = &before[code.len()..];
    let may_end_in_comment = || {
        let last_line = code.rsplit('\n').next().unwrap_or(code);
        ["//", "<!--", "-->"]
            .iter()
            .any(|comment| last_line.contains(comment))
    };
    if gap.contains(is_line_end) && may_end_in_comment() {
        return false;
    }
    code.is_empty() || code.ends_with(|c| BEFORE_AN_ARRAY.contains(c))
}

/// `[0]` or `["name"]`. The name itself is found by the word search.
fn is_written_out(index: &str) -> bool {
    let Some((index, _)) = index.split_once(']') else {
        return false;
    };
    let is_number = !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit());
    let is_text = |quote: char| {
        index
            .strip_prefix(quote)
            .and_then(|text| text.strip_suffix(quote))
            .is_some_and(|text| !text.contains([quote, '\\']))
    };
    is_number || is_text('"') || is_text('\'')
}
