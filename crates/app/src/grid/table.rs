use std::{mem, sync::Arc};

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::{ActiveTokens, Tokens, code_text};
use gpui::{
    AnyElement, AnyView, App, BackgroundExecutor, Context, Div, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, SharedString, Stateful, Styled, Window, div, prelude::FluentBuilder, px,
    transparent_black,
};
use gpui_component::table::{Column as TableColumn, TableDelegate, TableState};

use super::{
    GridEvent, HeaderClick, Nested,
    format::{Cells, Row},
    marks::{Marks, Paint},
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
    pub marks: Marks,
    /// Stands in the place of a cell.
    pub editor: Option<(CellAt, AnyView)>,
    pub header_click: HeaderClick,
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
            marks: Marks::default(),
            editor: None,
            header_click: HeaderClick::Selects,
            sizing: Sizing::FollowsRows,
            pointer: Pointer::Idle,
            background,
        }
    }

    /// Lets go of everything it holds.
    pub fn empty(&mut self) {
        *self = Self::new((Vec::new(), self.nested), self.background.clone());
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

    /// The widths stay. What was selected starts at `selected` now, or is selected no more.
    pub fn change(&mut self, (change, selected): (impl FnOnce(&mut Vec<Row>), Option<usize>)) {
        change(Arc::make_mut(&mut self.rows));
        let size = self.size();
        let moved = self.selection.zip(selected);
        self.selection = moved.and_then(|(it, row)| it.moved_to(row).within(size));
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

    /// The cell with its value, in the colours of what happened to it.
    fn painted(&self, cell: CellAt, (place, tokens): (Div, &Tokens)) -> Div {
        let value = self.rows[cell.row].get(cell.column).unwrap_or(&Value::Null);
        let paint = self.marks.paint(cell);
        let text = code_text(nested_text(value, self.nested)).truncate();
        let text = match (value_look(value), paint.colors(tokens)) {
            (Look::Null, None) => text.italic().text_color(tokens.dim),
            (Look::Null, Some((color, _))) => text.italic().text_color(color),
            (Look::Plain, Some((color, _))) => text.text_color(color),
            (Look::Plain, None) if self.marks.links.contains(&cell.column) => {
                text.text_color(tokens.accent)
            }
            (Look::Plain, None) => text,
        };
        let background = match self.is_selected(cell) {
            true => Some(tokens.accent_background),
            false => paint.colors(tokens).map(|(_, background)| background),
        };
        place
            .when_some(background, Styled::bg)
            .child(text.when(paint == Paint::Deleted, Styled::line_through))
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
            .child(code_text(self.marks.row_number(row)).text_size(px(11.5)))
            .into_any_element()
    }
}

impl EventEmitter<GridEvent> for TableState<Rows> {}

/// Freeing millions of values takes longer than a frame.
impl Drop for Rows {
    fn drop(&mut self) {
        let rows = mem::take(&mut self.rows);
        self.background.spawn(async move { drop(rows) }).detach();
    }
}

/// Fills its place.
fn cell_box(tokens: &Tokens) -> Div {
    div()
        .size_full()
        .px(CELL_PADDING)
        .border_r_1()
        .border_b_1()
        .border_color(tokens.line)
        .flex_none()
        .truncate()
        .line_height(px(28.))
}

/// Takes part in selecting with the mouse.
fn selectable_cell(pressed: Selection, cx: &mut Context<TableState<Rows>>) -> Div {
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
    cell_box(cx.tokens())
        .on_mouse_down(MouseButton::Left, on_press)
        .on_mouse_move(on_drag)
}

impl TableDelegate for Rows {
    fn has_more(&self, _: &App) -> bool {
        true
    }

    /// Whoever listens knows whether there is more.
    fn load_more(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) {
        cx.emit(GridEvent::NearEnd);
    }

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
        let place = match self.header_click {
            HeaderClick::Selects => selectable_cell(Selection::new(Span::Columns, cell), cx),
            HeaderClick::Sorts => cell_box(tokens).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| cx.emit(GridEvent::SortBy(column))),
            ),
        };
        let sorted = self.marks.sorted.filter(|sorted| sorted.column == column);
        place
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
            // The arrow takes the room of the type, so that the name stays whole.
            .child(match sorted {
                Some(sorted) => div()
                    .flex_none()
                    .text_color(tokens.muted)
                    .child(sorted.direction.arrow()),
                None => code_text(type_name.clone())
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(tokens.dim),
            })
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
        let cell = CellAt { row, column };
        if let Some((_, editor)) = self.editor.as_ref().filter(|(at, _)| *at == cell) {
            return cell_box(cx.tokens())
                .px_0()
                .child(editor.clone())
                .into_any_element();
        }
        selectable_cell(Selection::new(Span::Cells, cell), cx)
            .when(self.alignment(column) == Alignment::End, |place| {
                place.text_right()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, event: &MouseDownEvent, _, cx| {
                    let leads = table.delegate().marks.links.contains(&column);
                    match event.click_count {
                        1 if leads && event.modifiers.platform => cx.emit(GridEvent::Follow(cell)),
                        2 => cx.emit(GridEvent::Edit),
                        _ => {}
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |table, _, _, cx| {
                    table.delegate_mut().select_for_menu(cell);
                    cx.notify();
                }),
            )
            .map(|place| self.painted(cell, (place, cx.tokens())))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, position: usize, _: &App) -> Option<SharedString> {
        let Some(column) = position.checked_sub(ROW_NUMBERS) else {
            return Some(self.marks.row_number(row).into());
        };
        let value = self.rows.get(row)?.get(column).unwrap_or(&Value::Null);
        let text = match value_look(value) {
            Look::Null => "no value".into(),
            Look::Plain => nested_text(value, self.nested),
        };
        Some(match self.marks.paint(CellAt { row, column }).word() {
            Some(word) => format!("{word}: {text}").into(),
            None => text,
        })
    }

    /// The default joins every column, also those out of view, on each frame.
    fn row_label(&self, row: usize, _: &App) -> Option<SharedString> {
        Some(format!("Row {}", self.marks.row_number(row)).into())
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
