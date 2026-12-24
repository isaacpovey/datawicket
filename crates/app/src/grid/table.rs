use std::{mem, sync::Arc};

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::{ActiveTokens, code_text};
use gpui::{
    AnyElement, App, BackgroundExecutor, Context, Div, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Stateful, Styled, Window,
    div, prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::table::{Column as TableColumn, TableDelegate, TableState};

use super::{
    Nested,
    format::{Cells, Row},
    selection::{CellAt, GridSize, Reach, Selection, Span},
    text::{Alignment, alignment, nested_text, one_line},
    widths::{CELL_PADDING, NARROWEST, fitted_widths, has_enough_rows, row_number_width},
};

/// The columns come after the one with the row numbers.
pub const ROW_NUMBERS: usize = 1;

/// The rows of a result, how wide each column is, and what is selected.
pub struct Rows {
    pub columns: Arc<Vec<Column>>,
    pub rows: Arc<Vec<Row>>,
    pub selection: Option<Selection>,
    nested: Nested,
    widths: Vec<Pixels>,
    /// `None` until a column has a value that is not null.
    alignments: Vec<Option<Alignment>>,
    sizing: Sizing,
    pointer: Pointer,
    background: BackgroundExecutor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sizing {
    /// Until enough rows have come.
    FollowsRows,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pointer {
    Idle,
    Selecting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Widths {
    Changed,
    Same,
}

impl Rows {
    pub fn new((columns, nested): (Vec<Column>, Nested), background: BackgroundExecutor) -> Self {
        Self {
            nested,
            widths: fitted_widths(&columns, (&[], nested)),
            alignments: vec![None; columns.len()],
            columns: Arc::new(columns),
            rows: Arc::default(),
            selection: None,
            sizing: Sizing::FollowsRows,
            pointer: Pointer::Idle,
            background,
        }
    }

    pub fn push(&mut self, rows: Vec<Vec<Value>>) -> Widths {
        let first_new = self.rows.len();
        let numbers = row_number_width(first_new);
        Arc::make_mut(&mut self.rows).extend(rows.into_iter().map(Row::from));
        for (column, known) in self.alignments.iter_mut().enumerate() {
            if known.is_none() {
                *known = self.rows[first_new..]
                    .iter()
                    .find_map(|row| alignment(row.get(column)?));
            }
        }
        match self.sizing {
            Sizing::FollowsRows => {
                self.widths = fitted_widths(&self.columns, (&self.rows, self.nested));
                if has_enough_rows(&self.rows) {
                    self.sizing = Sizing::Settled;
                }
                Widths::Changed
            }
            Sizing::Settled if numbers == row_number_width(self.rows.len()) => Widths::Same,
            Sizing::Settled => Widths::Changed,
        }
    }

    /// Keeps the widths somebody chose, also when more rows come.
    pub fn keep_widths(&mut self, widths: &[Pixels]) {
        self.widths = widths[ROW_NUMBERS..].to_vec();
        self.sizing = Sizing::Settled;
    }

    pub fn size(&self) -> GridSize {
        GridSize {
            rows: self.rows.len(),
            columns: self.columns.len(),
        }
    }

    pub fn selected_cells(&self) -> Option<Cells> {
        Some(Cells {
            columns: Arc::clone(&self.columns),
            rows: Arc::clone(&self.rows),
            block: self.selection?.block(self.size()),
        })
    }

    pub fn alignment(&self, column: usize) -> Alignment {
        self.alignments
            .get(column)
            .copied()
            .flatten()
            .unwrap_or(Alignment::Start)
    }

    fn press(&mut self, reach: Reach, pressed: Selection) {
        self.pointer = Pointer::Selecting;
        self.selection = Some(match (reach, self.selection) {
            (Reach::Extend, Some(selection)) => selection.extended_to(pressed.head()),
            (Reach::Extend, None) | (Reach::Move, _) => pressed,
        });
    }

    fn drag_to(&mut self, cell: CellAt) {
        if self.pointer == Pointer::Selecting {
            self.selection = self.selection.map(|selection| selection.extended_to(cell));
        }
    }

    pub fn release(&mut self) {
        self.pointer = Pointer::Idle;
    }

    /// A right click acts on the selection when it lands in it, and otherwise on its own cell.
    fn select_for_menu(&mut self, cell: CellAt) {
        if !self.is_selected(cell) {
            self.selection = Some(Selection::new(Span::Cells, cell));
        }
    }

    pub fn is_selected(&self, cell: CellAt) -> bool {
        self.selection
            .is_some_and(|selection| selection.block(self.size()).contains(cell))
    }

    fn row_number(&self, row: usize, cx: &mut Context<TableState<Self>>) -> AnyElement {
        let tokens = cx.tokens();
        let block = self.selection.map(|selection| selection.block(self.size()));
        let is_selected = block.is_some_and(|block| block.rows.contains(&row));
        let cell = CellAt { row, column: 0 };
        selectable_cell(Selection::new(Span::Rows, cell), cx)
            .text_right()
            .text_color(if is_selected {
                tokens.muted
            } else {
                tokens.dim
            })
            .bg(tokens.background)
            .child(code_text((row + 1).to_string()).text_size(px(11.5)))
            .into_any_element()
    }
}

/// Freeing millions of values takes longer than a frame.
impl Drop for Rows {
    fn drop(&mut self) {
        let rows = mem::take(&mut self.rows);
        self.background.spawn(async move { drop(rows) }).detach();
    }
}

/// Fills its place, and takes part in selecting with the mouse.
fn selectable_cell(pressed: Selection, cx: &mut Context<TableState<Rows>>) -> Div {
    let line = cx.tokens().line;
    let on_press = cx.listener(move |table, event: &MouseDownEvent, _, cx| {
        let reach = if event.modifiers.shift {
            Reach::Extend
        } else {
            Reach::Move
        };
        table.delegate_mut().press(reach, pressed);
        cx.notify();
    });
    let on_drag = cx.listener(move |table, event: &MouseMoveEvent, _, cx| {
        let before = table.delegate().selection;
        if event.dragging() {
            table.delegate_mut().drag_to(pressed.head());
        }
        if table.delegate().selection != before {
            cx.notify();
        }
    });
    div()
        .size_full()
        .px(CELL_PADDING)
        .border_r_1()
        .border_b_1()
        .border_color(line)
        .flex_none()
        .truncate()
        .line_height(px(28.))
        .on_mouse_down(MouseButton::Left, on_press)
        .on_mouse_move(on_drag)
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len() + ROW_NUMBERS
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, position: usize, _: &App) -> TableColumn {
        let Some(column) = position.checked_sub(ROW_NUMBERS) else {
            return TableColumn::new("row numbers", "")
                .width(row_number_width(self.rows.len()))
                .p_0()
                .fixed_left()
                .resizable(false);
        };
        // Names can repeat, so the key is the position.
        TableColumn::new(column.to_string(), self.columns[column].name.clone())
            .width(self.widths[column])
            .min_width(NARROWEST)
            .p_0()
    }

    fn render_th(
        &mut self,
        position: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = cx.tokens();
        let Some(column) = position.checked_sub(ROW_NUMBERS) else {
            return div()
                .absolute()
                .inset_0()
                .border_r_1()
                .border_color(tokens.line)
                .into_any_element();
        };
        let Column { name, type_name } = &self.columns[column];
        let cell = CellAt { row: 0, column };
        selectable_cell(Selection::new(Span::Columns, cell), cx)
            // The table keeps room for a sort icon beside this, which would move the line.
            .absolute()
            .inset_0()
            .border_b_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(self.alignment(column) == Alignment::End, |header| {
                header.justify_end()
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(one_line(name)),
            )
            .child(
                code_text(type_name.clone())
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(tokens.dim),
            )
            .into_any_element()
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id("header").bg(cx.tokens().background)
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
    }

    /// Without the line under it, which would go on after the last column.
    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("row", row)).border_color(transparent_black())
    }

    fn render_td(
        &mut self,
        row: usize,
        position: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(column) = position.checked_sub(ROW_NUMBERS) else {
            return self.row_number(row, cx);
        };
        let tokens = cx.tokens();
        let cell = CellAt { row, column };
        let value = self.rows[row].get(column).unwrap_or(&Value::Null);
        let text = code_text(nested_text(value, self.nested));
        let text = match value_look(value) {
            Look::Null => text.italic().text_color(tokens.dim),
            Look::Plain => text,
        };
        selectable_cell(Selection::new(Span::Cells, cell), cx)
            .when(self.is_selected(cell), |place| {
                place.bg(tokens.accent_background)
            })
            .when(self.alignment(column) == Alignment::End, |place| {
                place.text_right()
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |table, _, _, cx| {
                    table.delegate_mut().select_for_menu(cell);
                    cx.notify();
                }),
            )
            .child(text.truncate())
            .into_any_element()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Dim and italic, so that it differs from the text "null".
    Null,
    Plain,
}

pub fn value_look(value: &Value) -> Look {
    if *value == Value::Null {
        Look::Null
    } else {
        Look::Plain
    }
}
