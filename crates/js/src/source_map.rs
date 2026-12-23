use crate::error::Position;

pub(crate) struct Insertion {
    /// In bytes from the start of the original.
    pub at: usize,
    pub text: String,
}

/// A script with code added to it, and the way back to where things were.
pub(crate) struct Rewritten<'a> {
    pub code: String,
    original: &'a str,
    insertions: Vec<Insertion>,
}

impl<'a> Rewritten<'a> {
    /// `insertions` run from the start of the source to its end, and add no line breaks.
    pub fn new(original: &'a str, insertions: Vec<Insertion>) -> Self {
        let added: usize = insertions
            .iter()
            .map(|insertion| insertion.text.len())
            .sum();
        let mut code = String::with_capacity(original.len() + added);
        let mut copied = 0;
        for Insertion { at, text } in &insertions {
            code.push_str(&original[copied..*at]);
            code.push_str(text);
            copied = *at;
        }
        code.push_str(&original[copied..]);
        Self {
            code,
            original,
            insertions,
        }
    }

    /// Both are counted from 1 and point into the rewritten code. The column is in bytes.
    pub fn original_position(&self, line: usize, column: usize) -> Option<Position> {
        let line_index = line.checked_sub(1)?;
        let in_code = line_starts(&self.code).nth(line_index)? + column.checked_sub(1)?;
        let line_start = line_starts(self.original).nth(line_index)?;
        let offset = self.original_offset(in_code);
        let before = self.original.get(line_start..offset)?;
        Some(Position {
            line,
            column: before.chars().count() + 1,
            offset,
        })
    }

    fn original_offset(&self, in_code: usize) -> usize {
        let mut added = 0;
        for Insertion { at, text } in &self.insertions {
            if in_code < at + added {
                break;
            }
            if in_code < at + added + text.len() {
                return *at;
            }
            added += text.len();
        }
        (in_code - added).min(self.original.len())
    }
}

/// JavaScript also ends a line at a lone carriage return and at U+2028 and U+2029.
fn line_starts(source: &str) -> impl Iterator<Item = usize> {
    let breaks = source.char_indices().filter_map(|(index, c)| {
        let next = index + c.len_utf8();
        let ends_line = match c {
            '\r' => !source[next..].starts_with('\n'),
            other => matches!(other, '\n' | '\u{2028}' | '\u{2029}'),
        };
        ends_line.then_some(next)
    });
    std::iter::once(0).chain(breaks)
}
