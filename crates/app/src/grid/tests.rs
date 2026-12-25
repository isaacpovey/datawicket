use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use datawicket_core::{engine::Column, value::Value};
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ListOffset, Modifiers,
    MouseButton, ParentElement, Pixels, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, point, px,
};
use gpui_component::{
    Root,
    table::{TableDelegate, TableState},
};

use super::{
    Csv, Grid, GridSetup, Json, Layout, RowFormat, TabSeparated,
    format::Cells,
    keys::StepSelection,
    marks::{Marks, RowMark},
    selection::{Reach, Step},
    table::{ROW_NUMBERS, Rows},
};
use crate::{
    actions::{self, ShowDetails},
    test_world::press_and_release,
};

const FORMATS: &[&dyn RowFormat] = &[&TabSeparated, &Csv, &Json];

/// Counts how often the grid asked for the details panel.
struct Frame {
    grid: Entity<Grid>,
    asked_for_details: Rc<Cell<usize>>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let asked = Rc::clone(&self.asked_for_details);
        div()
            .size_full()
            .on_action(move |_: &ShowDetails, _, _| asked.set(asked.get() + 1))
            .child(self.grid.clone())
    }
}

struct Open<'a> {
    grid: Entity<Grid>,
    asked_for_details: Rc<Cell<usize>>,
    cx: &'a mut VisualTestContext,
}

fn rows(count: i64) -> Vec<Vec<Value>> {
    (0..count)
        .map(|id| vec![Value::Int64(id), Value::Text(format!("order {id}"))])
        .collect()
}

fn columns(count: usize) -> Vec<Column> {
    let names = ["id", "name"].into_iter().cycle().take(count);
    names
        .map(|name| Column {
            name: name.to_owned(),
            type_name: "text".to_owned(),
        })
        .collect()
}

fn setup(columns: Vec<Column>) -> GridSetup {
    GridSetup {
        columns,
        formats: FORMATS,
        layout: Layout::Table,
        nested: super::Nested::Written,
    }
}

fn open(cx: &mut TestAppContext) -> Open<'_> {
    let open = open_empty(columns(2), cx);
    open.grid
        .update(open.cx, |grid, cx| grid.push(rows(500), cx));
    open.cx.run_until_parked();
    open
}

fn open_empty(columns: Vec<Column>, cx: &mut TestAppContext) -> Open<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let asked_for_details = Rc::new(Cell::new(0));
    let asked = Rc::clone(&asked_for_details);
    let mut grid = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let content = cx.new(|cx| Grid::new(setup(columns), window, cx));
        content.focus_handle(cx).focus(window, cx);
        grid = Some(content.clone());
        let frame = cx.new(|_| Frame {
            grid: content,
            asked_for_details: asked,
        });
        Root::new(frame, window, cx)
    });
    let grid = grid.unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    Open {
        grid,
        asked_for_details,
        cx,
    }
}

impl Open<'_> {
    fn first_row_on_screen(&mut self) -> usize {
        self.cx.run_until_parked();
        self.grid.read_with(self.cx, |grid, cx| {
            grid.table.read(cx).visible_range().rows().start
        })
    }

    fn columns_on_screen(&mut self) -> Range<usize> {
        self.cx.run_until_parked();
        self.grid
            .read_with(self.cx, |grid, cx| fully_visible(grid.table.read(cx)))
    }

    fn width_of_the_first_column(&mut self) -> Pixels {
        self.cx.run_until_parked();
        self.grid.read_with(self.cx, |grid, cx| {
            grid.table.read(cx).col_width(ROW_NUMBERS).unwrap()
        })
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.run_until_parked();
        self.cx.read_from_clipboard()?.text()
    }
}

#[gpui::test]
fn a_copy_shares_the_rows_until_more_come(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.cx.simulate_keystrokes("cmd-a");
    let shares = |open: &mut Open, cells: &Cells| {
        open.grid.read_with(open.cx, |grid, cx| {
            Arc::ptr_eq(&grid.rows(cx).rows, &cells.rows)
        })
    };
    let cells = open
        .grid
        .read_with(open.cx, |grid, cx| grid.rows(cx).selected_cells().unwrap());
    assert!(shares(&mut open, &cells));
    open.grid.update(open.cx, |grid, cx| grid.push(rows(1), cx));
    assert!(!shares(&mut open, &cells));
    assert_eq!(cells.text(&TabSeparated).lines().count(), 500);
}

#[gpui::test]
fn rows_that_arrive_leave_the_ones_on_screen_where_they_are(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.cx.simulate_keystrokes("down cmd-down");
    let before = open.first_row_on_screen();
    assert!(before > 0);
    open.grid
        .update(open.cx, |grid, cx| grid.push(rows(5_000), cx));
    assert_eq!(open.first_row_on_screen(), before);
}

#[gpui::test]
fn a_step_past_the_edge_scrolls_by_one_row(cx: &mut TestAppContext) {
    let mut open = open(cx);
    let on_screen = open.grid.read_with(open.cx, |grid, cx| {
        grid.table.read(cx).visible_range().rows().len()
    });
    let to_the_last = "down ".repeat(on_screen);
    open.cx.simulate_keystrokes(to_the_last.trim());
    let before = open.first_row_on_screen();
    open.cx.simulate_keystrokes("down down down");
    assert_eq!(open.first_row_on_screen(), before + 3);
}

/// Counts from the first column with values, and leaves out one that is cut off by a pixel or more.
fn fully_visible(table: &TableState<Rows>) -> Range<usize> {
    let scroll = &table.horizontal_scroll_handle;
    let left = -scroll.offset().x - px(1.);
    let right = left + scroll.bounds().size.width + px(2.);
    let widths = (ROW_NUMBERS..).map_while(|column| table.col_width(column));
    let edges: Vec<_> = widths
        .scan(px(0.), |end, width| {
            let start = *end;
            *end += width;
            Some((start, *end))
        })
        .collect();
    let first = edges.iter().position(|(start, _)| *start >= left);
    let last = edges.iter().rposition(|(_, end)| *end <= right);
    first.unwrap()..last.unwrap() + 1
}

#[gpui::test]
fn the_selected_column_stays_on_screen(cx: &mut TestAppContext) {
    let mut open = open_empty(columns(60), cx);
    open.grid.update(open.cx, |grid, cx| {
        grid.push(vec![vec![Value::Text("a value".into()); 60]], cx);
    });
    open.cx.simulate_keystrokes("down");
    let before = open.columns_on_screen();
    assert!(before.end < 60);
    for column in 1..60 {
        open.cx.simulate_keystrokes("right");
        assert!(
            open.columns_on_screen().contains(&column),
            "right to {column}"
        );
    }
    for column in (0..59).rev() {
        open.cx.simulate_keystrokes("left");
        assert!(
            open.columns_on_screen().contains(&column),
            "left to {column}"
        );
    }
}

#[gpui::test]
fn a_column_somebody_dragged_keeps_its_width(cx: &mut TestAppContext) {
    let mut open = open_empty(columns(2), cx);
    open.grid.update(open.cx, |grid, cx| grid.push(rows(3), cx));
    let before = open.width_of_the_first_column();
    let numbers = open.grid.read_with(open.cx, |grid, cx| {
        grid.table.read(cx).col_width(0).unwrap()
    });
    let edge = numbers + before - px(3.);
    let at = |by: f32| point(edge + px(by), px(15.));
    let (left, none) = (MouseButton::Left, Modifiers::none());
    open.cx.simulate_mouse_down(at(0.), left, none);
    for by in [10., 80.] {
        open.cx.simulate_mouse_move(at(by), left, none);
    }
    open.cx.simulate_mouse_up(at(80.), left, none);
    assert_eq!(open.width_of_the_first_column(), before + px(80.));

    open.grid
        .update(open.cx, |grid, cx| grid.push(rows(500), cx));
    assert_eq!(open.width_of_the_first_column(), before + px(80.));
}

/// The second copy can be ready before the first one, in any order the seeds come up with.
#[gpui::test(iterations = 30)]
fn only_the_latest_copy_changes_the_clipboard(cx: &mut TestAppContext) {
    let mut open = open(cx);
    let other = open
        .cx
        .update(|window, cx| cx.new(|cx| Grid::new(setup(columns(1)), window, cx)));
    let one_row = vec![vec![Value::Text("newer".into())]];
    other.update(open.cx, |grid, cx| {
        grid.push(one_row, cx);
        grid.select_everything(cx);
    });
    open.cx.simulate_keystrokes("down");
    let first = open.grid.clone();
    first.update(open.cx, |grid, cx| grid.copy(Cells::plain_text, cx));
    other.update(open.cx, |grid, cx| grid.copy(Cells::plain_text, cx));
    assert_eq!(open.clipboard().as_deref(), Some("newer"));
}

#[gpui::test]
fn a_range_chosen_with_the_keyboard_is_copied(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.cx
        .simulate_keystrokes("down down shift-down shift-right cmd-c");
    assert_eq!(
        open.clipboard().as_deref(),
        Some("1\torder 1\n2\torder 2\n")
    );
}

#[gpui::test]
fn the_copy_menu_works_without_a_mouse(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.cx.simulate_keystrokes("down shift-right alt-cmd-c");
    open.cx.run_until_parked();
    // Copy, tab-separated, CSV.
    open.cx.simulate_keystrokes("down down down");
    press_and_release(open.cx, "enter");
    assert_eq!(open.clipboard().as_deref(), Some("id,name\n0,order 0\n"));
}

struct ShowsDetails(Entity<Grid>);

impl Render for ShowsDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let details = self.0.read(cx).details(cx);
        div().size_full().children(details)
    }
}

#[gpui::test]
fn only_the_details_on_screen_are_built_and_they_stay_in_place(cx: &mut TestAppContext) {
    let open = open_empty(columns(500), cx);
    let grid = open.grid.clone();
    let row = |text: &str| vec![Value::Text(text.into()); 500];
    grid.update(open.cx, |grid, cx| {
        grid.push(vec![row("short"), row("two\nlines")], cx);
    });
    open.cx.simulate_keystrokes("down");
    let details = grid.read_with(open.cx, |grid, _| grid.details.list.clone());
    let (_, cx) = TestAppContext::add_window_view(open.cx, |_, _| ShowsDetails(grid.clone()));
    let height = |position| details.bounds_for_item(position).map(|it| it.size.height);
    let short = height(0).unwrap();
    assert_eq!(height(400), None);

    details.scroll_to_reveal_item(100);
    cx.refresh().unwrap();
    cx.run_until_parked();
    let before = details.logical_scroll_top().item_ix;
    assert!(before > 0);
    assert_eq!(height(before), Some(short));
    let step = StepSelection {
        step: Step::Down,
        reach: Reach::Move,
    };
    grid.update(cx, |grid, cx| grid.step(&step, cx));
    cx.refresh().unwrap();
    cx.run_until_parked();
    assert_eq!(details.logical_scroll_top().item_ix, before);
    assert!(height(before).unwrap() > short);
}

#[gpui::test]
fn details_stay_at_the_same_column_when_its_value_is_shorter_in_the_next_row(
    cx: &mut TestAppContext,
) {
    let open = open_empty(columns(500), cx);
    let grid = open.grid.clone();
    let row = |text: &str| vec![Value::Text(text.into()); 500];
    grid.update(open.cx, |grid, cx| {
        grid.push(vec![row(&"line\n".repeat(100)), row("short")], cx);
    });
    open.cx.simulate_keystrokes("down");
    let details = grid.read_with(open.cx, |grid, _| grid.details.list.clone());
    let (_, cx) = TestAppContext::add_window_view(open.cx, |_, _| ShowsDetails(grid.clone()));
    details.scroll_to(ListOffset {
        item_ix: 100,
        offset_in_item: px(1000.),
    });
    cx.update(|window, _| window.refresh());
    let height = || details.bounds_for_item(100).unwrap().size.height;
    assert!(height() > px(2000.));

    let step = StepSelection {
        step: Step::Down,
        reach: Reach::Move,
    };
    grid.update(cx, |grid, cx| grid.step(&step, cx));
    cx.run_until_parked();
    let top = details.logical_scroll_top();
    assert_eq!(top.item_ix, 100);
    assert!(top.offset_in_item < height());
}

#[gpui::test]
fn space_asks_for_the_whole_row(cx: &mut TestAppContext) {
    let open = open(cx);
    open.cx.simulate_keystrokes("down space");
    assert_eq!(open.asked_for_details.get(), 1);
}

#[gpui::test]
fn the_rows_go_with_the_window(cx: &mut TestAppContext) {
    let it = open(cx);
    let table = it.grid.read_with(it.cx, |grid, _| grid.table.downgrade());
    drop(it.grid);
    it.cx.update(|window, _| window.remove_window());
    it.cx.run_until_parked();
    let left = table.read_with(it.cx, |table, _| table.delegate().rows.len());
    assert!(matches!(left, Ok(0) | Err(_)));
}

#[gpui::test]
fn a_screen_reader_gets_what_a_cell_shows(cx: &mut TestAppContext) {
    let it = open_empty(columns(3), cx);
    let texts = ["null", "two\nlines"].map(|text| Value::Text(text.into()));
    let row = [vec![Value::Null], texts.to_vec()].concat();
    it.grid.update(it.cx, |grid, cx| {
        grid.push(vec![row], cx);
        let table = grid.table.read(cx);
        let labels = [0, 1, 2, 3].map(|column| table.delegate().cell_label(0, column, cx));
        let expected = ["1", "no value", "null", "two↵lines"].map(|text| Some(text.into()));
        assert_eq!(labels, expected);
        assert_eq!(table.delegate().row_label(0, cx), Some("Row 1".into()));
    });
}

#[gpui::test]
fn a_screen_reader_gets_what_happened_to_a_cell(cx: &mut TestAppContext) {
    let it = open_empty(columns(1), cx);
    it.grid.update(it.cx, |grid, cx| {
        grid.push(vec![vec![Value::Int32(1)]; 4], cx);
        let changed = RowMark::Changed(vec![vec![0]]);
        let marks = Marks {
            rows: [(0, RowMark::New), (1, changed), (2, RowMark::Deleted)].into(),
            ..Marks::default()
        };
        grid.mark(marks, cx);
        let table = grid.table.read(cx);
        let labels = [0, 1, 2, 3].map(|row| table.delegate().cell_label(row, 1, cx));
        let expected = ["new: 1", "changed: 1", "deleted: 1", "1"];
        assert_eq!(labels, expected.map(|text| Some(text.into())));
    });
}
