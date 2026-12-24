use std::{
    fmt::{self, Write},
    str::Chars,
};

use super::text::Cut;

/// Bytes read for each character shown. Only text that is nearly all space needs more.
const READ_FOR_EACH: usize = 20;

/// Spreads JSON over lines, up to this many characters. Works on the text, because reading it
/// into numbers and maps would round some values and drop repeated keys.
pub fn pretty(json: &str, characters: usize) -> Cut {
    let read = json.floor_char_boundary(characters * READ_FOR_EACH);
    let mut out = Cut::at(characters);
    // It only fails when it is full.
    write_pretty(&mut out, &json[..read]).unwrap_or(());
    out.is_cut |= read < json.len();
    out
}

fn write_pretty(out: &mut Cut, json: &str) -> fmt::Result {
    let mut depth: usize = 0;
    let mut rest = json.trim_start().chars();
    while let Some(character) = rest.next() {
        match character {
            '"' => {
                out.write_char('"')?;
                write_rest_of_string(out, &mut rest)?;
            }
            '{' | '[' => {
                out.write_char(character)?;
                let after = rest.as_str().trim_start();
                if after.starts_with(['}', ']']) {
                    out.write_str(&after[..1])?;
                    rest = after[1..].chars();
                } else {
                    depth += 1;
                    new_line(out, depth)?;
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                new_line(out, depth)?;
                out.write_char(character)?;
            }
            ',' => {
                out.write_char(',')?;
                new_line(out, depth)?;
            }
            ':' => out.write_str(": ")?,
            space if space.is_ascii_whitespace() => {}
            other => out.write_char(other)?,
        }
    }
    Ok(())
}

fn new_line(out: &mut Cut, depth: usize) -> fmt::Result {
    out.write_char('\n')?;
    (0..depth).try_for_each(|_| out.write_str("  "))
}

/// Up to and with its closing quote.
fn write_rest_of_string(out: &mut Cut, rest: &mut Chars<'_>) -> fmt::Result {
    let mut is_escaped = false;
    for character in rest {
        out.write_char(character)?;
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_json_changes_only_the_space_between_values() {
        for (text, expected) in [
            ("1.10", "1.10"),
            ("{ }", "{}"),
            (
                r#"{"b":[1,2.50],"a":{"k":"x, {y}: \"z\""},"a":[]}"#,
                "{\n  \"b\": [\n    1,\n    2.50\n  ],\n  \"a\": {\n    \"k\": \"x, {y}: \\\"z\\\"\"\n  },\n  \"a\": []\n}",
            ),
            (r#"{"open": "never closed"#, "{\n  \"open\": \"never closed"),
        ] {
            assert_eq!(pretty(text, 1000).text, expected);
        }
    }

    #[test]
    fn pretty_json_does_not_read_through_endless_space() {
        let space = " ".repeat(10_000);
        for json in [
            format!("{space}1"),
            format!("[{space}1]"),
            format!("[1{space}]"),
        ] {
            assert!(pretty(&json, 50).is_cut);
        }
    }

    #[test]
    fn pretty_json_stops_at_its_limit_however_deep_the_input_is() {
        assert_eq!(pretty(&"[".repeat(1_000_000), 50).text.chars().count(), 50);
    }
}
