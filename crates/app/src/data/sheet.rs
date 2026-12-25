//! What shows the rows: a grid for those of a table, and a tree for documents.

use std::{collections::BTreeMap, ops::Range};

use datawicket_core::{engine::Column, value::Value};
use gpui::{AnyElement, AnyView, App, AppContext, Entity, FocusHandle, Focusable, IntoElement};

use super::{
    InWindow,
    changes::{Edited, RowId},
    spot::{Spot, differences},
};
use crate::{
    grid::{
        CellAt, Csv, Formats, Grid, GridSetup, Json, Layout, Marks, MoreInMenu, Nested, Row,
        RowMark, TabSeparated,
    },
    tree::{Moved, NodePath, Outline, Shared, Tree},
};

const FORMATS: Formats = &[&TabSeparated, &Csv, &Json];
const OPEN_AT_FIRST: usize = 3;

#[derive(Clone)]
pub enum Sheet {
    Rows(Entity<Grid>),
    Documents(Entity<Tree>),
}

impl Sheet {
    pub fn new(
        (columns, rows): (Option<Vec<Column>>, Vec<Vec<Value>>),
        (window, cx): InWindow<'_, '_>,
    ) -> Self {
        let Some(columns) = columns else {
            let documents = Value::Array(rows.into_iter().flatten().collect());
            let outline = Outline::at_first((&documents, OPEN_AT_FIRST));
            let root = Shared::new(documents.into(), cx);
            return Self::Documents(cx.new(|cx| Tree::with_outline((root, outline), cx)));
        };
        let setup = GridSetup {
            columns,
            formats: FORMATS,
            layout: Layout::Table,
            nested: Nested::Written,
        };
        let grid = cx.new(|cx| Grid::new(setup, window, cx).sorting_by_header(cx));
        grid.update(cx, |grid, cx| grid.push(rows, cx));
        Self::Rows(grid)
    }

    pub fn add_to_menu(&self, more: MoreInMenu, cx: &mut App) {
        match self {
            Self::Rows(grid) => grid.update(cx, |grid, _| grid.add_to_menu(more)),
            Self::Documents(tree) => tree.update(cx, |tree, _| tree.add_to_menu(more)),
        }
    }

    pub fn len(&self, cx: &App) -> usize {
        match self {
            Self::Rows(grid) => grid.read(cx).row_count(cx),
            Self::Documents(tree) => tree.read(cx).documents().len(),
        }
    }

    /// To look at. A copy of a large document takes too long to make one for every frame.
    pub fn values<'a>(&self, position: usize, cx: &'a App) -> Option<&'a [Value]> {
        match self {
            Self::Rows(grid) => grid.read(cx).row(position, cx).map(AsRef::as_ref),
            Self::Documents(tree) => {
                let document = tree.read(cx).documents().get(position)?;
                Some(std::slice::from_ref(document))
            }
        }
    }

    /// To keep.
    pub fn row(&self, position: usize, cx: &App) -> Option<Row> {
        match self {
            Self::Rows(grid) => grid.read(cx).row(position, cx).cloned(),
            Self::Documents(tree) => {
                let document = tree.read(cx).documents().get(position)?;
                Some([document.clone()].into())
            }
        }
    }

    /// `None` when each row is a document.
    pub fn columns<'a>(&self, cx: &'a App) -> Option<&'a [Column]> {
        match self {
            Self::Rows(grid) => Some(grid.read(cx).columns(cx)),
            Self::Documents(_) => None,
        }
    }

    /// The value that the keyboard acts on.
    pub fn selected(&self, cx: &App) -> Option<Spot> {
        match self {
            Self::Rows(grid) => {
                let (_, CellAt { row, column }) = grid.read(cx).selected(cx)?;
                let path = vec![column];
                Some(Spot { row, path })
            }
            Self::Documents(tree) => {
                let NodePath(path) = tree.read(cx).selected()?;
                let (row, below) = path.split_first()?;
                Some(Spot {
                    row: *row,
                    path: [&[0], below].concat(),
                })
            }
        }
    }

    /// Every row and column that something is selected in.
    pub fn selection(&self, cx: &App) -> Vec<Spot> {
        let Self::Rows(grid) = self else {
            return self.selected(cx).into_iter().collect();
        };
        let Some((block, _)) = grid.read(cx).selected(cx) else {
            return Vec::new();
        };
        let columns = block.columns;
        let cells = block.rows.flat_map(|row| {
            let columns = columns.clone();
            columns.map(move |column| Spot {
                row,
                path: vec![column],
            })
        });
        cells.collect()
    }

    /// Every row that something is selected in.
    pub fn selected_rows(&self, cx: &App) -> Option<Range<usize>> {
        match self {
            Self::Rows(grid) => Some(grid.read(cx).selected(cx)?.0.rows),
            Self::Documents(_) => {
                let row = self.selected(cx)?.row;
                Some(row..row + 1)
            }
        }
    }

    pub fn select(&self, spot: &Spot, cx: &mut App) {
        match self {
            Self::Rows(grid) => {
                let column = spot.path.first().copied().unwrap_or(0);
                let cell = CellAt {
                    row: spot.row,
                    column,
                };
                grid.update(cx, |grid, cx| grid.select(cell, cx));
            }
            Self::Documents(tree) => tree.update(cx, |tree, cx| tree.select(node(spot), cx)),
        }
    }

    pub fn edit_in(&self, editor: Option<(&Spot, AnyView)>, cx: &mut App) {
        match self {
            Self::Rows(grid) => {
                let editor = editor.map(|(spot, editor)| {
                    let column = spot.path.first().copied().unwrap_or(0);
                    let row = spot.row;
                    (CellAt { row, column }, editor)
                });
                grid.update(cx, |grid, cx| grid.edit_in(editor, cx));
            }
            Self::Documents(tree) => {
                let editor = editor.map(|(spot, editor)| (node(spot), editor));
                tree.update(cx, |tree, cx| tree.edit_in(editor, cx));
            }
        }
    }

    /// Below the ones there are.
    pub fn push(&self, rows: Vec<Vec<Value>>, cx: &mut App) {
        let selected = self.selected_rows(cx).map(|rows| rows.start);
        match self {
            Self::Rows(grid) => grid.update(cx, |grid, cx| grid.push(rows, cx)),
            Self::Documents(tree) => tree.update(cx, |tree, cx| {
                let add = |documents: &mut Vec<Value>| documents.extend(rows.into_iter().flatten());
                let moved = Moved {
                    selected,
                    ..Moved::default()
                };
                tree.change_documents((add, &moved), cx);
            }),
        }
    }

    /// Other rows in the place of all there are. What is on screen stays where it is. `selected`
    /// is where the rows start now that are selected, if they are among them.
    pub fn replace(&self, (rows, selected): (Vec<Vec<Value>>, Option<usize>), cx: &mut App) {
        match self {
            Self::Rows(grid) => grid.update(cx, |grid, cx| {
                let rows = rows.into_iter().map(Row::from).collect();
                grid.change_rows((|all: &mut Vec<_>| *all = rows, selected), cx);
            }),
            Self::Documents(tree) => tree.update(cx, |tree, cx| {
                let moved = Moved {
                    changed: (0..rows.len()).collect(),
                    selected,
                    ..Moved::default()
                };
                let documents = rows.into_iter().flatten().collect();
                tree.change_documents((|all: &mut Vec<_>| *all = documents, &moved), cx);
            }),
        }
    }

    pub fn go_to_top(&self, cx: &mut App) {
        match self {
            Self::Rows(grid) => grid.update(cx, Grid::go_to_top),
            Self::Documents(tree) => tree.update(cx, Tree::go_to_top),
        }
    }

    /// Shows what is edited now, after it was edited in another way before.
    pub fn follow(&self, (before, now): (&Edited, &Edited), cx: &mut App) {
        let gone = before.new.len();
        let added = now.new.len();
        let selected = self.selected_rows(cx).map(|rows| rows.start);
        let selected = selected.and_then(|row| match row.checked_sub(gone) {
            Some(loaded) => Some(added + loaded),
            // Nobody knows which of the new ones came or went.
            None => (gone == added).then_some(row),
        });
        let loaded = before.touched.keys().chain(now.touched.keys());
        let changed: BTreeMap<usize, Row> = loaded
            .filter_map(|position| {
                let shown = now.touched.get(position).map(|it| it.shown().clone());
                let back = || Some(before.touched.get(position)?.before.clone());
                Some((added + position, shown.or_else(back)?))
            })
            .collect();
        match self {
            Self::Rows(grid) => {
                let new = now.new.clone();
                let change = |rows: &mut Vec<Row>| {
                    rows.splice(..gone.min(rows.len()), new);
                    put(rows, changed);
                };
                grid.update(cx, |grid, cx| grid.change_rows((change, selected), cx));
            }
            Self::Documents(tree) => {
                let first = |row: &Row| row.first().cloned().unwrap_or(Value::Null);
                let new: Vec<_> = now.new.iter().map(first).collect();
                let moved = Moved {
                    dropped: gone,
                    added,
                    changed: changed.keys().copied().collect(),
                    selected,
                };
                let change = |documents: &mut Vec<Value>| {
                    documents.splice(..gone.min(documents.len()), new);
                    let changed = changed
                        .iter()
                        .map(|(position, row)| (*position, first(row)));
                    put(documents, changed);
                };
                tree.update(cx, |tree, cx| tree.change_documents((change, &moved), cx));
            }
        }
    }

    pub fn mark(&self, marks: Marks, cx: &mut App) {
        match self {
            Self::Rows(grid) => grid.update(cx, |grid, cx| grid.mark(marks, cx)),
            Self::Documents(tree) => tree.update(cx, |tree, cx| tree.mark(marks.rows, cx)),
        }
    }

    pub fn details(&self, cx: &App) -> Option<AnyElement> {
        match self {
            Self::Rows(grid) => grid.read(cx).details(cx),
            Self::Documents(tree) => Tree::details(tree, cx),
        }
    }

    pub fn element(&self) -> AnyElement {
        match self {
            Self::Rows(grid) => grid.clone().into_any_element(),
            Self::Documents(tree) => tree.clone().into_any_element(),
        }
    }
}

impl Focusable for Sheet {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Rows(grid) => grid.focus_handle(cx),
            Self::Documents(tree) => tree.focus_handle(cx),
        }
    }
}

fn put<T>(all: &mut [T], changed: impl IntoIterator<Item = (usize, T)>) {
    for (position, new) in changed {
        if let Some(place) = all.get_mut(position) {
            *place = new;
        }
    }
}

/// A tree counts documents where a row has columns.
fn node(spot: &Spot) -> NodePath {
    let below = spot.path.iter().skip(1).copied();
    NodePath([spot.row].into_iter().chain(below).collect())
}

/// How each row that is not saved yet is painted.
pub fn row_marks(edited: &Edited) -> BTreeMap<usize, RowMark> {
    let new = (0..edited.new.len()).map(|position| (position, RowMark::New));
    let touched = edited.touched.iter().map(|(position, touched)| {
        let mark = match &touched.after {
            None => RowMark::Deleted,
            Some(after) => {
                let columns = touched.before.iter().zip(after.iter()).enumerate();
                let places = columns.flat_map(|(column, (before, after))| {
                    let below = differences(before, after).into_iter();
                    below.map(move |below| [vec![column], below].concat())
                });
                RowMark::Changed(places.collect())
            }
        };
        (edited.position_of(RowId::Loaded(*position)), mark)
    });
    let is_saved = |position: usize| edited.saved.contains(&edited.id_at(position));
    new.chain(touched)
        .filter(|(position, _)| !is_saved(*position))
        .collect()
}
