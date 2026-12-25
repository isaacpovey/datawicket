use std::ops::Range;

/// Counted from zero, among the values. The column of row numbers is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellAt {
    pub row: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub rows: usize,
    pub columns: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Cells,
    Rows,
    Columns,
}

/// Everything between two cells, or the whole rows or columns they are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    span: Span,
    /// Where it started. Stays when the selection is extended.
    anchor: CellAt,
    head: CellAt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub rows: Range<usize>,
    pub columns: Range<usize>,
}

impl Block {
    pub fn contains(&self, cell: CellAt) -> bool {
        self.rows.contains(&cell.row) && self.columns.contains(&cell.column)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    FirstRow,
    LastRow,
    FirstColumn,
    LastColumn,
}

/// Whether a step or a click starts a new selection or stretches the one there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Move,
    Extend,
}

/// Roughly what one screen shows.
const PAGE_ROWS: usize = 20;

impl Selection {
    pub fn new(span: Span, cell: CellAt) -> Self {
        Self {
            span,
            anchor: cell,
            head: cell,
        }
    }

    pub fn everything(size: GridSize) -> Self {
        Self {
            span: Span::Rows,
            anchor: CellAt { row: 0, column: 0 },
            head: last_cell(size),
        }
    }

    pub fn extended_to(self, head: CellAt) -> Self {
        Self { head, ..self }
    }

    /// As large as before, with its first row here.
    pub fn moved_to(self, row: usize) -> Self {
        let first = self.anchor.row.min(self.head.row);
        let moved = |cell: CellAt| CellAt {
            row: cell.row - first + row,
            ..cell
        };
        Self {
            anchor: moved(self.anchor),
            head: moved(self.head),
            ..self
        }
    }

    /// `None` when nothing is left to select.
    pub fn within(self, size: GridSize) -> Option<Self> {
        let last = last_cell(size);
        let fitted = |cell: CellAt| CellAt {
            row: cell.row.min(last.row),
            column: cell.column.min(last.column),
        };
        (size.rows > 0 && size.columns > 0).then(|| Self {
            span: self.span,
            anchor: fitted(self.anchor),
            head: fitted(self.head),
        })
    }

    /// The cell the keyboard acts on, and whose row the details panel shows.
    pub fn head(self) -> CellAt {
        self.head
    }

    pub fn stepped(self, (step, reach): (Step, Reach), size: GridSize) -> Self {
        let last = last_cell(size);
        let CellAt { row, column } = self.head;
        let head = match step {
            Step::Up => self.at_row(row.saturating_sub(1)),
            Step::Down => self.at_row((row + 1).min(last.row)),
            Step::PageUp => self.at_row(row.saturating_sub(PAGE_ROWS)),
            Step::PageDown => self.at_row((row + PAGE_ROWS).min(last.row)),
            Step::FirstRow => self.at_row(0),
            Step::LastRow => self.at_row(last.row),
            Step::Left => self.at_column(column.saturating_sub(1)),
            Step::Right => self.at_column((column + 1).min(last.column)),
            Step::FirstColumn => self.at_column(0),
            Step::LastColumn => self.at_column(last.column),
        };
        match reach {
            Reach::Move => Self::new(Span::Cells, head),
            Reach::Extend => self.extended_to(head),
        }
    }

    fn at_row(self, row: usize) -> CellAt {
        CellAt { row, ..self.head }
    }

    fn at_column(self, column: usize) -> CellAt {
        CellAt {
            column,
            ..self.head
        }
    }

    pub fn block(self, size: GridSize) -> Block {
        let between = |a: usize, b: usize| a.min(b)..a.max(b) + 1;
        let rows = between(self.anchor.row, self.head.row);
        let columns = between(self.anchor.column, self.head.column);
        match self.span {
            Span::Cells => Block { rows, columns },
            Span::Rows => Block {
                rows,
                columns: 0..size.columns,
            },
            Span::Columns => Block {
                rows: 0..size.rows,
                columns,
            },
        }
    }
}

fn last_cell(size: GridSize) -> CellAt {
    CellAt {
        row: size.rows.saturating_sub(1),
        column: size.columns.saturating_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: GridSize = GridSize {
        rows: 100,
        columns: 5,
    };

    fn at(row: usize, column: usize) -> CellAt {
        CellAt { row, column }
    }

    fn block(rows: Range<usize>, columns: Range<usize>) -> Block {
        Block { rows, columns }
    }

    #[test]
    fn covers_everything_between_its_ends_whichever_came_first() {
        for (span, expected) in [
            (Span::Cells, block(2..5, 1..4)),
            (Span::Rows, block(2..5, 0..5)),
            (Span::Columns, block(0..100, 1..4)),
        ] {
            for (from, to) in [(at(2, 3), at(4, 1)), (at(4, 1), at(2, 3))] {
                let selection = Selection::new(span, from).extended_to(to);
                assert_eq!(selection.block(SIZE), expected);
            }
        }
        assert_eq!(Selection::everything(SIZE).block(SIZE), block(0..100, 0..5));
    }

    #[test]
    fn steps_stop_at_the_edges() {
        for (from, step, expected) in [
            (at(0, 0), Step::Up, at(0, 0)),
            (at(0, 0), Step::Left, at(0, 0)),
            (at(99, 4), Step::Down, at(99, 4)),
            (at(99, 4), Step::Right, at(99, 4)),
            (at(50, 2), Step::Down, at(51, 2)),
            (at(5, 2), Step::PageUp, at(0, 2)),
            (at(50, 2), Step::PageDown, at(70, 2)),
            (at(50, 2), Step::LastRow, at(99, 2)),
            (at(50, 2), Step::FirstColumn, at(50, 0)),
        ] {
            let moved = Selection::new(Span::Cells, from).stepped((step, Reach::Move), SIZE);
            assert_eq!(moved, Selection::new(Span::Cells, expected), "{step:?}");
        }
    }

    #[test]
    fn extending_keeps_the_start_and_moving_begins_again_from_the_end() {
        let start = Selection::new(Span::Cells, at(10, 2));
        let extended = start
            .stepped((Step::Down, Reach::Extend), SIZE)
            .stepped((Step::Left, Reach::Extend), SIZE);
        assert_eq!(extended.block(SIZE), block(10..12, 1..3));
        let moved = extended.stepped((Step::Down, Reach::Move), SIZE);
        assert_eq!(moved, Selection::new(Span::Cells, at(12, 1)));
    }

    #[test]
    fn a_selection_is_cut_to_the_rows_that_are_left() {
        let at = |row, column| CellAt { row, column };
        let selection = Selection::new(Span::Cells, at(2, 1)).extended_to(at(9, 3));
        let size = |rows| GridSize { rows, columns: 3 };
        let fitted = selection.within(size(5)).unwrap();
        assert_eq!((fitted.anchor, fitted.head), (at(2, 1), at(4, 2)));
        assert_eq!(selection.within(size(0)), None);
    }
}
