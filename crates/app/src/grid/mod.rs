//! Shows rows as a table or as JSON, and copies them. Knows nothing about where they come from.

mod details;
mod format;
mod json;
mod json_view;
mod keys;
mod selection;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod widths;

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy, Styled, Subscription,
    Task, UniformListScrollHandle, Window, div, px,
};
use gpui_component::{
    FocusableExt, Sizable, Size,
    menu::{ContextMenuExt, ShowContextMenu},
    table::{DataTable, TableEvent, TableState},
};

pub use self::{
    details::{Details, field},
    format::{Csv, Formats, Json, RowFormat, RowOf, TabSeparated, is_no_value, no_value},
    keys::{SelectEverything, shortcuts},
    text::{cell_text, one_line, visible, write_text},
};
use self::{
    format::Cells,
    keys::{CopyIn, StepSelection, copy_menu},
    selection::{CellAt, Selection, Span},
    table::{ROW_NUMBERS, Rows, Widths},
};
use crate::actions::{CopyCells, CopyCellsAs, OpenRow, ShowDetails};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Table,
    Json,
}

/// Replacing it gives up an older copy, from whichever view, that is not ready yet.
pub struct LatestCopy {
    pub _task: Task<()>,
}

impl Global for LatestCopy {}

pub struct Grid {
    table: Entity<TableState<Rows>>,
    formats: Formats,
    layout: Layout,
    json_keys: Vec<String>,
    json_scroll: UniformListScrollHandle,
    json_focus: FocusHandle,
    details: Details,
    _dragged: Subscription,
}

pub struct GridSetup {
    pub columns: Vec<Column>,
    pub formats: Formats,
    pub layout: Layout,
    pub nested: Nested,
}

/// What a cell shows of a list or a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nested {
    Written,
    /// Only how much there is in it.
    Summarised,
}

impl Grid {
    pub fn new(setup: GridSetup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let json_keys = Json.labels(&setup.columns);
        let rows = Rows::new(
            (setup.columns, setup.nested),
            cx.background_executor().clone(),
        );
        let table = cx.new(|cx| {
            TableState::new(rows, window, cx)
                .sortable(false)
                .col_movable(false)
                .row_selectable(false)
                .col_selectable(false)
                .cell_selectable(false)
        });
        let dragged = cx.subscribe(&table, |_, table, event: &TableEvent, cx| {
            if let TableEvent::ColumnWidthsChanged(widths) = event {
                table.update(cx, |table, _| table.delegate_mut().keep_widths(widths));
            }
        });
        Self {
            table,
            formats: setup.formats,
            layout: setup.layout,
            json_keys,
            json_scroll: UniformListScrollHandle::new(),
            json_focus: cx.focus_handle().tab_stop(true),
            details: Details::default(),
            _dragged: dragged,
        }
    }

    /// What is on screen stays where it is.
    pub fn push(&mut self, rows: Vec<Vec<Value>>, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            match table.delegate_mut().push(rows) {
                Widths::Changed => table.refresh(cx),
                Widths::Same => {}
            }
            cx.notify();
        });
        cx.notify();
    }

    pub fn row_count(&self, cx: &App) -> usize {
        self.rows(cx).size().rows
    }

    pub fn show_as(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.layout = layout;
        cx.notify();
    }

    fn rows<'a>(&self, cx: &'a App) -> &'a Rows {
        self.table.read(cx).delegate()
    }

    fn step(&mut self, action: &StepSelection, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let rows = table.delegate_mut();
            let size = rows.size();
            if size.rows == 0 || size.columns == 0 {
                return;
            }
            let selection = match rows.selection {
                Some(selection) => selection.stepped((action.step, action.reach), size),
                None => Selection::new(Span::Cells, CellAt { row: 0, column: 0 }),
            };
            rows.selection = Some(selection);
            let head = selection.head();
            // The table's own `scroll_to_row` brings a row from below to the top, a page further.
            table
                .vertical_scroll_handle
                .scroll_to_item(head.row, ScrollStrategy::Nearest);
            table.scroll_to_col(head.column + ROW_NUMBERS, cx);
            self.json_scroll
                .scroll_to_item(json_view::line_of(head, size), ScrollStrategy::Nearest);
            cx.notify();
        });
        cx.notify();
    }

    fn select_everything(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let rows = table.delegate_mut();
            rows.selection = Some(Selection::everything(rows.size()));
            cx.notify();
        });
    }

    /// Writes the text away from the UI thread, because there can be millions of cells.
    fn copy(&self, write: impl FnOnce(&Cells) -> String + Send + 'static, cx: &mut Context<Self>) {
        let Some(cells) = self.rows(cx).selected_cells() else {
            return;
        };
        let text = cx.background_spawn(async move { write(&cells) });
        let task = cx.spawn(async move |_, cx| {
            let text = text.await;
            cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        });
        cx.set_global(LatestCopy { _task: task });
    }

    fn copy_in(&self, position: usize, cx: &mut Context<Self>) {
        if let Some(format) = self.formats.get(position).copied() {
            self.copy(move |cells| cells.text(format), cx);
        }
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.layout {
            Layout::Table => DataTable::new(&self.table)
                .with_size(Size::Small)
                .header_row_height(px(30.))
                .bordered(false)
                .fixed_cols_border(false)
                .focus_ring(false)
                .into_any_element(),
            Layout::Json => self.json_lines(cx).into_any_element(),
        }
    }
}

impl Focusable for Grid {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.layout {
            Layout::Table => self.table.focus_handle(cx),
            Layout::Json => self.json_focus.clone(),
        }
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let formats = self.formats;
        let release = cx.listener(|grid, _, _, cx| {
            grid.table
                .update(cx, |table, _| table.delegate_mut().release());
        });
        div()
            .size_full()
            .key_context("Grid")
            .bg(cx.tokens().background)
            .on_action(cx.listener(|grid, action: &StepSelection, _, cx| grid.step(action, cx)))
            .on_action(cx.listener(|grid, _: &SelectEverything, _, cx| grid.select_everything(cx)))
            .on_action(cx.listener(|grid, _: &CopyCells, _, cx| grid.copy(Cells::plain_text, cx)))
            .on_action(cx.listener(|grid, format: &CopyIn, _, cx| grid.copy_in(format.0, cx)))
            .on_action(|_: &CopyCellsAs, window, cx| {
                window.dispatch_action(Box::new(ShowContextMenu), cx);
            })
            .on_action(|_: &OpenRow, window, cx| {
                window.dispatch_action(Box::new(ShowDetails), cx);
            })
            .capture_any_mouse_up(release)
            .child(
                div()
                    .id("grid")
                    .size_full()
                    .child(self.content(cx))
                    .context_menu(move |menu, _, _| copy_menu(menu, formats)),
            )
    }
}
