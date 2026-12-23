//! Reads the parts of a script that QuickJS and the parser which finds its statements can
//! disagree about, by QuickJS's rules.

/// White space and comments between two pieces of code.
pub(crate) struct Gap {
    pub end: usize,
    /// Whether QuickJS would end a statement here that has no semicolon.
    pub ends_line: bool,
}

pub(crate) fn gap_after(source: &str, start: usize) -> Gap {
    let mut end = start;
    let mut ends_line = false;
    if start == 0 && source.starts_with("#!") {
        end = line(source).len();
    }
    loop {
        let code = &source[end..];
        let is_line_start = ends_line || start == 0;
        let skipped = if let Some(gap) = space(code).or_else(|| block_comment(code)) {
            ends_line |= gap.contains(is_line_end);
            gap
        } else if starts_line_comment(code) || (is_line_start && code.starts_with("-->")) {
            line(code)
        } else {
            return Gap { end, ends_line };
        };
        end += skipped.len();
    }
}

pub(crate) fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

pub(crate) fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn space(code: &str) -> Option<&str> {
    let after = code.strip_prefix(is_space)?;
    Some(&code[..code.len() - after.len()])
}

fn block_comment(code: &str) -> Option<&str> {
    let length = code.strip_prefix("/*")?.find("*/")?;
    Some(&code[..length + 4])
}

fn starts_line_comment(code: &str) -> bool {
    code.starts_with("//") || code.starts_with("<!--")
}

/// QuickJS takes U+2028 and U+2029 as part of the comment they end, and not as a line end.
fn line(code: &str) -> &str {
    let line = code.split_inclusive(is_line_end).next().unwrap_or(code);
    line.trim_end_matches(['\n', '\r'])
}

/// Whether code that starts like this can carry on an expression from the line above.
pub(crate) fn may_continue(code: &str) -> bool {
    let second = code.chars().nth(1);
    match code.chars().next() {
        Some('+') => second != Some('+'),
        Some('-') => second != Some('-'),
        Some('!') => second == Some('='),
        Some('.') => !second.is_some_and(|c| c.is_ascii_digit()),
        Some(c) if "([`,/*%=<>&|^?:".contains(c) => true,
        _ => matches!(first_word(code), "in" | "instanceof"),
    }
}

pub(crate) fn starts_declaration(code: &str) -> bool {
    match first_word(code) {
        "let" | "function" | "class" => true,
        "async" => first_word(&code[gap_after(code, "async".len()).end..]) == "function",
        _ => false,
    }
}

fn first_word(code: &str) -> &str {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '\\');
    &code[..code.find(|c| !is_part(c)).unwrap_or(code.len())]
}

/// Whether `"use strict"` is among the strings a script starts with.
pub(crate) fn opens_strict(source: &str) -> bool {
    let mut at = gap_after(source, 0).end;
    while let Some(text) = string(&source[at..]) {
        if ["'use strict'", "\"use strict\""].contains(&text) {
            return true;
        }
        at = gap_after(source, at + text.len()).end;
        if source[at..].starts_with(';') {
            at = gap_after(source, at + 1).end;
        }
    }
    false
}

fn string(code: &str) -> Option<&str> {
    let quote = code.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut is_escaped = false;
    let length = code[1..].find(|c| {
        let ends = c == quote && !is_escaped;
        is_escaped = c == '\\' && !is_escaped;
        ends
    })?;
    Some(&code[..length + 2])
}
