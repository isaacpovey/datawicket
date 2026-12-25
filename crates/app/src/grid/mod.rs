//! Shows rows as a table or as JSON, and copies them. Knows nothing about where they come from.

mod details;
mod format;
mod json;
mod json_view;
mod keys;
mod marks;
mod selection;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod widths;

use std::rc::Rc;

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Global, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollStrategy, Styled, Subscription, Task, UniformListScrollHandle, Window, div, px,
};
use gpui_component::{
    FocusableExt, Sizable, Size,
    menu::{ContextMenuExt, PopupMenu, ShowContextMenu},
    table::{DataTable, TableEvent, TableState},
};

pub use self::{
    details::{Details, field},
    format::{Csv, Formats, Json, Row, RowFormat, RowOf, TabSeparated, is_no_value, no_value},
    keys::{SelectEverything, shortcuts},
    marks::{Direction, Marks, Paint, RowMark, Sorted},
    selection::{Block, CellAt},
    text::{Alignment, alignment, cell_text, full_text, one_line, visible},
};
use self::{
    format::Cells,
    keys::{CopyIn, StepSelection, copy_menu},
    selection::{Selection, Span},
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

/// What a click on the name of a column does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderClick {
    Selects,
    Sorts,
}

/// For whoever owns the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridEvent {
    /// The last rows are about to come into view.
    NearEnd,
    SortBy(usize),
    /// Goes where the value of this cell leads.
    Follow(CellAt),
    /// Changes the cell with the keyboard.
    Edit,
}

impl EventEmitter<GridEvent> for Grid {}

/// Adds the owner's own entries to the menu of the cells.
pub type MoreInMenu = Rc<dyn Fn(PopupMenu, &App) -> PopupMenu>;

pub struct Grid {
    table: Entity<TableState<Rows>>,
    formats: Formats,
    layout: Layout,
    json_keys: Vec<String>,
    json_scroll: UniformListScrollHandle,
    json_focus: FocusHandle,
    details: Details,
    more_in_menu: Option<MoreInMenu>,
    _table_events: [Subscription; 2],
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
        let told = cx.subscribe(&table, |_, _, event: &GridEvent, cx| cx.emit(*event));
        // gpui-component 1.1 never frees a table that was drawn: it holds its menu, which holds it.
        cx.on_release(|grid, cx| {
            grid.table
                .update(cx, |table, _| table.delegate_mut().empty());
        })
        .detach();
        Self {
            table,
            formats: setup.formats,
            layout: setup.layout,
            json_keys,
            json_scroll: UniformListScrollHandle::new(),
            json_focus: cx.focus_handle().tab_stop(true),
            details: Details::default(),
            more_in_menu: None,
            _table_events: [dragged, told],
        }
    }

    pub fn sorting_by_header(self, cx: &mut Context<Self>) -> Self {
        self.table.update(cx, |table, _| {
            table.delegate_mut().header_click = HeaderClick::Sorts;
        });
        self
    }

    pub fn add_to_menu(&mut self, more: MoreInMenu) {
        self.more_in_menu = Some(more);
    }

    pub fn mark(&mut self, marks: Marks, cx: &mut Context<Self>) {
        self.update_rows(cx, |rows| rows.marks = marks);
    }

    /// Puts something in the place of a cell, or takes it away again.
    pub fn edit_in(&mut self, editor: Option<(CellAt, AnyView)>, cx: &mut Context<Self>) {
        self.update_rows(cx, |rows| rows.editor = editor);
    }

    /// Whoever changes them says at which row what is selected starts now, if it is still there.
    pub fn change_rows(
        &mut self,
        change: (impl FnOnce(&mut Vec<Row>), Option<usize>),
        cx: &mut Context<Self>,
    ) {
        self.update_rows(cx, |rows| rows.change(change));
    }

    fn update_rows(&self, cx: &mut Context<Self>, update: impl FnOnce(&mut Rows)) {
        self.table.update(cx, |table, cx| {
            update(table.delegate_mut());
            cx.notify();
        });
        cx.notify();
    }

    pub fn row<'a>(&self, position: usize, cx: &'a App) -> Option<&'a Row> {
        self.rows(cx).rows.get(position)
    }

    pub fn columns<'a>(&self, cx: &'a App) -> &'a [Column] {
        &self.rows(cx).columns
    }

    /// What is selected, and the cell in it that the keyboard acts on.
    pub fn selected(&self, cx: &App) -> Option<(Block, CellAt)> {
        let rows = self.rows(cx);
        let selection = rows.selection?;
        Some((selection.block(rows.size()), selection.head()))
    }

    /// With nothing selected.
    pub fn go_to_top(&mut self, cx: &mut Context<Self>) {
        self.update_rows(cx, |rows| rows.selection = None);
        let scroll = &self.table.read(cx).vertical_scroll_handle;
        scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    pub fn select(&mut self, cell: CellAt, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let rows = table.delegate_mut();
            rows.selection = Selection::new(Span::Cells, cell).within(rows.size());
            table
                .vertical_scroll_handle
                .scroll_to_item(cell.row, ScrollStrategy::Nearest);
            table.scroll_to_col(cell.column + ROW_NUMBERS, cx);
            cx.notify();
        });
        cx.notify();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // What is typed in an editor must not act on cells.
        let is_typing = self.rows(cx).editor.is_some() && !self.focus_handle(cx).is_focused(window);
        let formats = self.formats;
        let more = self.more_in_menu.clone();
        let release = cx.listener(|grid, _, _, cx| {
            grid.table
                .update(cx, |table, _| table.delegate_mut().release());
        });
        div()
            .size_full()
            .key_context(match is_typing {
                true => "GridWithEditor",
                false => "Grid",
            })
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
                    .context_menu(move |menu, _, cx| {
                        let menu = copy_menu(menu, formats);
                        match &more {
                            Some(more) => more(menu, cx),
                            None => menu,
                        }
                    }),
            )
    }
}
