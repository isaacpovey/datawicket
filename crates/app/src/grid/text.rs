use std::fmt::{self, Write};

use datawicket_core::{text::write_text, value::Value};
use gpui::SharedString;

use super::Nested;
use crate::tree::summary;

/// Laying out a line costs its whole length, so a long value is cut before that.
pub const LINE_CHARACTERS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    Start,
    /// Numbers, so that their digits line up.
    End,
}

pub fn alignment(value: &Value) -> Option<Alignment> {
    match value {
        Value::Null => None,
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_) => {
            Some(Alignment::End)
        }
        Value::Bool(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Array(_)
        | Value::Document(_)
        | Value::Tagged { .. } => Some(Alignment::Start),
    }
}

/// The exact value, however long.
pub fn full_text(value: &Value) -> String {
    let mut text = String::new();
    // A `String` takes everything that is written to it.
    write_text(&mut text, value).unwrap_or(());
    text
}

/// One line that shows as much of the value as a cell can hold.
pub fn cell_text(value: &Value) -> SharedString {
    let mut line = Cut::at(LINE_CHARACTERS);
    // It only fails when the line is full.
    write_text(&mut line, value).unwrap_or(());
    line.on_one_line()
}

pub fn nested_text(value: &Value, nested: Nested) -> SharedString {
    match (nested, summary(value)) {
        (Nested::Summarised, Some(summary)) => summary.into(),
        (Nested::Summarised, None) | (Nested::Written, _) => cell_text(value),
    }
}

/// As much of a text as a line can hold.
pub fn one_line(text: &str) -> SharedString {
    let mut line = Cut::at(LINE_CHARACTERS);
    // It only fails when the line is full.
    line.write_str(text).unwrap_or(());
    line.on_one_line()
}

pub fn visible(text: &str) -> SharedString {
    text.chars().map(on_one_line).collect::<String>().into()
}

/// Marks what would break the line, and characters that could make the text read as another.
fn on_one_line(character: char) -> char {
    match character {
        '\n' => '↵',
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
        control if control.is_control() => ' ',
        visible => visible,
    }
}

/// Fails once it holds this many characters, which stops whoever is writing.
pub struct Cut {
    pub text: String,
    pub is_cut: bool,
    left: usize,
}

impl Cut {
    pub fn at(characters: usize) -> Self {
        Self {
            text: String::new(),
            is_cut: false,
            left: characters,
        }
    }

    fn on_one_line(mut self) -> SharedString {
        if self.is_cut {
            self.text.push('…');
        }
        visible(&self.text)
    }
}

impl Write for Cut {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            let Some(left) = self.left.checked_sub(1) else {
                self.is_cut = true;
                return Err(fmt::Error);
            };
            self.left = left;
            self.text.push(character);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_shows_one_line_that_is_not_too_long() {
        let text = |text: &str| cell_text(&Value::Text(text.to_owned()));
        assert_eq!(text("two\r\nlines\tand a tab"), "two ↵lines and a tab");
        assert_eq!(text("safe\u{202e}exe.txt"), "safe\u{fffd}exe.txt");
        assert_eq!(text(&"é".repeat(300)), "é".repeat(300));
        assert_eq!(text(&"é".repeat(301)), format!("{}…", "é".repeat(300)));
    }
}
