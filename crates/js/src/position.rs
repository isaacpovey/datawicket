use crate::lexing::is_line_end;

/// A place in the script as the user wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Counted from 1.
    pub line: usize,
    /// Counted from 1, in characters.
    pub column: usize,
    /// In bytes from the start of the source.
    pub offset: usize,
}

impl Position {
    /// `None` when `offset` is past the end or inside a character.
    pub(crate) fn at(source: &str, offset: usize) -> Option<Self> {
        let (line_index, line_start) = line_starts(source)
            .take_while(|start| *start <= offset)
            .enumerate()
            .last()?;
        let before = source.get(line_start..offset)?;
        Some(Self {
            line: line_index + 1,
            column: before.chars().count() + 1,
            offset,
        })
    }

    /// Both are counted from 1, and QuickJS counts columns in bytes.
    pub(crate) fn from_quickjs(source: &str, line: usize, column: usize) -> Option<Self> {
        let line_start = line_starts(source).nth(line.checked_sub(1)?)?;
        let offset = line_start + column.checked_sub(1)?;
        Self::at(source, offset.min(source.len()))
    }
}

/// JavaScript also ends a line at a lone carriage return and at U+2028 and U+2029.
fn line_starts(source: &str) -> impl Iterator<Item = usize> {
    let breaks = source.char_indices().filter_map(|(index, c)| {
        let next = index + c.len_utf8();
        let ends_line = match c {
            '\r' => !source[next..].starts_with('\n'),
            other => is_line_end(other),
        };
        ends_line.then_some(next)
    });
    std::iter::once(0).chain(breaks)
}
