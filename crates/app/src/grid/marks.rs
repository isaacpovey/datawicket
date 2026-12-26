use std::collections::{BTreeMap, BTreeSet};

use datawicket_ui::Tokens;
use gpui::Hsla;

use super::selection::CellAt;

/// What the owner of a grid says about its rows and columns besides their values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    pub sorted: Option<Sorted>,
    /// Columns whose values lead somewhere.
    pub links: BTreeSet<usize>,
    /// New ones come before all others.
    pub rows: BTreeMap<usize, RowMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sorted {
    pub column: usize,
    pub direction: Direction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowMark {
    New,
    Deleted,
    /// At these places in it: a column, and the way down from there.
    Changed(Vec<Vec<usize>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Plain,
    New,
    Changed,
    Deleted,
}

impl RowMark {
    /// Of what is at this place in the row, or in what is there.
    pub fn paint(&self, place: &[usize]) -> Paint {
        match self {
            Self::New => Paint::New,
            Self::Deleted => Paint::Deleted,
            Self::Changed(places) if places.iter().any(|it| place.starts_with(it)) => {
                Paint::Changed
            }
            Self::Changed(_) => Paint::Plain,
        }
    }
}

impl Direction {
    pub fn arrow(self) -> &'static str {
        match self {
            Self::Up => "↑",
            Self::Down => "↓",
        }
    }
}

impl Paint {
    pub fn colors(self, tokens: &Tokens) -> Option<(Hsla, Hsla)> {
        match self {
            Self::Plain => None,
            Self::New => Some((tokens.green, tokens.green_background)),
            Self::Changed => Some((tokens.amber, tokens.amber_background)),
            Self::Deleted => Some((tokens.red, tokens.red_background)),
        }
    }
}

impl Paint {
    /// For a screen reader, which gets no colours.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::New => Some("new"),
            Self::Changed => Some("changed"),
            Self::Deleted => Some("deleted"),
        }
    }
}

impl Marks {
    pub fn paint(&self, cell: CellAt) -> Paint {
        let mark = self.rows.get(&cell.row);
        mark.map_or(Paint::Plain, |mark| mark.paint(&[cell.column]))
    }

    /// Counts only the rows that the server has.
    pub fn row_number(&self, row: usize) -> String {
        let is_new = |mark: &RowMark| *mark == RowMark::New;
        if self.rows.get(&row).is_some_and(is_new) {
            return "+".to_owned();
        }
        let above = self.rows.values().take_while(|mark| is_new(mark)).count();
        (row + 1 - above).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_painted_by_what_happened_to_it() {
        let marks = Marks {
            rows: BTreeMap::from([
                (0, RowMark::New),
                (1, RowMark::Changed(vec![vec![1]])),
                (2, RowMark::Deleted),
            ]),
            ..Marks::default()
        };
        for (row, column, expected) in [
            (0, 0, Paint::New),
            (1, 0, Paint::Plain),
            (1, 1, Paint::Changed),
            (2, 1, Paint::Deleted),
            (3, 1, Paint::Plain),
        ] {
            assert_eq!(marks.paint(CellAt { row, column }), expected);
        }
    }

    #[test]
    fn new_rows_have_no_number_and_do_not_shift_the_others() {
        let marks = Marks {
            rows: BTreeMap::from([(0, RowMark::New), (1, RowMark::New), (3, RowMark::Deleted)]),
            ..Marks::default()
        };
        let numbers: Vec<_> = (0..4).map(|row| marks.row_number(row)).collect();
        assert_eq!(numbers, ["+", "+", "1", "2"]);
        assert_eq!(Marks::default().row_number(0), "1");
    }
}
