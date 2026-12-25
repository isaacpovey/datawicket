//! Text that a program chose for itself, shown so that it cannot pass for something else.

use std::{ops::Range, os::unix::ffi::OsStrExt, path::Path};

use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// More than any language puts on one letter. A long pile of them covers the lines around it.
const MOST_MARKS: usize = 3;

/// With characters that cannot be seen, or that change how the others look, as their codes. Also
/// `<`, or nobody could tell a code from a text that looks like one.
pub fn visible(text: &str) -> String {
    let mut marks = 0;
    let shown = text.chars().map(|character| {
        marks = match is_mark(character) {
            true => marks + 1,
            false => 0,
        };
        match is_plain(character) && character != '<' && marks <= MOST_MARKS {
            true => character.to_string(),
            false => code(character),
        }
    });
    shown.collect()
}

fn code(character: char) -> String {
    format!("<U+{:04X}>", u32::from(character))
}

/// For what is shown in quotes, so that it cannot end them.
pub fn without_quotes(text: &str) -> String {
    let shown = text.chars().map(|character| match is_quote(character) {
        true => code(character),
        false => character.to_string(),
    });
    // One can be an apostrophe. Two look like a quote.
    let shown = shown.collect::<String>();
    shown.replace("''", &code('\'').repeat(2))
}

/// The same for a path, which can also hold bytes that are not text. `~` stands for `home`.
pub fn visible_path(path: &Path, home: &Path) -> String {
    let (start, rest) = match path.strip_prefix(home) {
        Ok(rest) => ("~/", rest),
        Err(_) => ("", path),
    };
    let chunks = rest.as_os_str().as_bytes().utf8_chunks().map(|chunk| {
        let not_text = chunk.invalid().iter().map(|byte| format!("<{byte:02X}>"));
        visible(chunk.valid()) + &not_text.collect::<String>()
    });
    start.to_owned() + &chunks.collect::<String>()
}

/// Less than this is not worth a cut: saying so takes as much room.
const LEAST_LEFT_OUT: usize = 20;
/// Such as `<U+10FFFF>`.
const LONGEST_CODE: usize = 10;

/// Leaves out the middle of a long text, and says how much is missing. The start and the end stay,
/// because the end of a path names the program. Codes stay whole.
pub fn shortened(text: &str, most: usize) -> String {
    let text: Vec<char> = text.chars().collect();
    if text.len() < most + LEAST_LEFT_OUT {
        return text.into_iter().collect();
    }
    let start = most / 3;
    let end = text.len() - (most - start);
    let start = code_around(&text, start).map_or(start, |code| code.start);
    let end = code_around(&text, end).map_or(end, |code| code.end);
    let part = |range: Range<usize>| text.get(range).unwrap_or(&[]).iter().collect::<String>();
    let (left, right) = (part(0..start), part(end..text.len()));
    format!("{left} … {} characters … {right}", end - start)
}

/// The code that a cut before this character would go through.
fn code_around(text: &[char], cut: usize) -> Option<Range<usize>> {
    let (before, after) = text.split_at_checked(cut)?;
    let start = before.iter().rposition(|it| matches!(it, '<' | '>'))?;
    let end = cut + after.iter().position(|it| *it == '>')? + 1;
    let is_code = before.get(start) == Some(&'<') && end - start <= LONGEST_CODE;
    is_code.then_some(start..end)
}

fn is_plain(character: char) -> bool {
    match character {
        ' ' => true,
        // Soft hyphen, joiners, direction marks, fillers, variation selectors, private use, controls
        // of hieroglyphs, shorthand and music, and tags.
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'
        | '\u{1160}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{2800}'
        | '\u{3164}'
        | '\u{e000}'..='\u{f8ff}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffc}'
        | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{10ffff}' => false,
        _ => !character.is_control() && !character.is_whitespace(),
    }
}

/// Drawn on the character before it.
fn is_mark(character: char) -> bool {
    matches!(
        character.general_category(),
        GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark
    )
}

fn is_quote(character: char) -> bool {
    matches!(
        character,
        '"' | '\u{ab}'
            | '\u{bb}'
            | '\u{2ba}'
            | '\u{2dd}'
            | '\u{2ee}'
            | '\u{5f4}'
            | '\u{2018}'..='\u{201f}'
            | '\u{2032}'..='\u{2037}'
            | '\u{2057}'
            | '\u{275b}'..='\u{2760}'
            | '\u{3003}'
            | '\u{301d}'..='\u{301f}'
            | '\u{ff02}'
            | '\u{1f676}'..='\u{1f678}'
    )
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, path::PathBuf};

    use super::*;

    #[test]
    fn nothing_in_a_name_stays_hidden() {
        for (name, shown) in [
            ("claude", "claude"),
            ("Überprüfer 2.0 (日本語) 🤖", "Überprüfer 2.0 (日本語) 🤖"),
            ("claude\u{200b}", "claude<U+200B>"),
            ("cl\u{ad}aude", "cl<U+00AD>aude"),
            ("\u{202e}edualc", "<U+202E>edualc"),
            (
                "claude\n\nSigned by us",
                "claude<U+000A><U+000A>Signed by us",
            ),
            ("a\u{a0}b\tc\u{3000}d", "a<U+00A0>b<U+0009>c<U+3000>d"),
            ("a\u{e0061}\u{f8ff}", "a<U+E0061><U+F8FF>"),
            ("\u{1b}[31mred", "<U+001B>[31mred"),
            ("a<U+000A>b", "a<U+003C>U+000A>b"),
            ("\u{1bca0}\u{1d173}\u{13430}", "<U+1BCA0><U+1D173><U+13430>"),
            ("Việt e\u{302}\u{301}", "Việt e\u{302}\u{301}"),
            (
                "e\u{301}\u{301}\u{301}\u{301}\u{489}e",
                "e\u{301}\u{301}\u{301}<U+0301><U+0489>e",
            ),
            (&"\u{93c}".repeat(4), "\u{93c}\u{93c}\u{93c}<U+093C>"),
            ("हिन्दी में", "हिन्दी में"),
        ] {
            assert_eq!(visible(name), shown);
        }
    }

    #[test]
    fn nothing_in_a_name_ends_its_quotes() {
        for (name, shown) in [
            ("Somebody's agent", "Somebody's agent"),
            ("a\" b", "a<U+0022> b"),
            ("a'' b", "a<U+0027><U+0027> b"),
            ("a\u{2032}\u{2032} b", "a<U+2032><U+2032> b"),
            ("\u{1f676}\u{1f677}\u{1f678}", "<U+1F676><U+1F677><U+1F678>"),
        ] {
            assert_eq!(without_quotes(name), shown);
        }
    }

    #[test]
    fn a_path_shows_every_byte_and_where_home_is() {
        let home = Path::new("/Users/me");
        let odd = PathBuf::from(OsStr::from_bytes(b"/bin/cla\xffude"));
        for (path, shown) in [
            (
                Path::new("/Users/me/.local/bin/claude"),
                "~/.local/bin/claude",
            ),
            (Path::new("/Users/mean/claude"), "/Users/mean/claude"),
            (Path::new("/opt/a\rb"), "/opt/a<U+000D>b"),
            (&odd, "/bin/cla<FF>ude"),
            (Path::new("/bin/cla<FF>ude"), "/bin/cla<U+003C>FF>ude"),
        ] {
            assert_eq!(visible_path(path, home), shown);
        }
    }

    #[test]
    fn a_long_text_keeps_its_start_and_its_end() {
        assert_eq!(shortened("claude", 6), "claude");
        for (text, shown) in [
            // Not worth it.
            ("0123456789abcdef", "0123456789abcdef"),
            (
                "0123456789abcdefghijklmnopqrstuvwxyz",
                "012 … 27 characters … uvwxyz",
            ),
            (
                "a<U+000A>56789abcdefghijklmnopqrst<U+000A>xyz",
                "a … 41 characters … xyz",
            ),
            (
                "a<b456789abcdefghijklmnopqrstu>xyz",
                "a<b … 25 characters … tu>xyz",
            ),
        ] {
            assert_eq!(shortened(text, 9), shown);
        }
        let long = format!("/{}/evil", "ü".repeat(1000));
        assert!(shortened(&long, 30).ends_with("/evil"));
    }
}
