//! What was selected, typed or picked belongs to a row, wherever that row is by now.

use super::*;
use crate::{
    data::{conflict::Pick, resolving::Resolution},
    grid::RowMark,
};

impl Opened<'_> {
    /// The ids of the rows that would be deleted.
    fn ids_to_delete(&mut self) -> Vec<Value> {
        let marks = self.read(|view, _| row_marks(view.changes.now()));
        let ids = self.ids();
        let deleted = marks.into_iter().filter(|(_, it)| *it == RowMark::Deleted);
        deleted.map(|(row, _)| ids[row].clone()).collect()
    }

    fn refresh(&mut self) {
        self.press("cmd-r");
        self.wait_until_read();
    }

    fn selected(&mut self) -> Option<spot::Spot> {
        self.read(|view, cx| view.shown.as_ref()?.sheet.selected(cx))
    }
}

#[gpui::test]
fn a_refresh_keeps_the_row_selected_and_not_its_place(cx: &mut TestAppContext) {
    let mut it = open_orders(5, cx);
    it.select(1, &[2]);
    it.press("shift-down");
    it.store(|rows| rows.insert(0, order(9)));
    it.refresh();
    it.press("cmd-backspace");
    assert_eq!(it.ids_to_delete(), [2, 3].map(Value::Int32));
}

#[gpui::test]
fn nothing_is_selected_when_the_row_is_gone(cx: &mut TestAppContext) {
    let mut it = open_orders(5, cx);
    for (first, last) in [(1, 1), (0, 1)] {
        it.select(first, &[2]);
        for _ in first..last {
            it.press("shift-down");
        }
        it.store(|rows| {
            rows.remove(1);
        });
        it.refresh();
        assert_eq!(it.selected(), None);
        it.press("cmd-backspace alt-backspace cmd-d enter");
        assert!(!it.read(|view, _| view.has_unsaved()));
    }
}

#[gpui::test]
fn new_rows_that_come_and_go_take_no_other_along(cx: &mut TestAppContext) {
    let mut it = open_orders(5, cx);
    it.select(1, &[0]);
    // The copy is selected, and gone after the undo.
    it.press("cmd-d cmd-z cmd-backspace");
    assert_eq!(it.changes(), 0);
    it.select(1, &[0]);
    it.press("cmd-d");
    it.act(|view, (window, cx)| view.add_row((window, cx)));
    it.select(3, &[0]);
    it.press("cmd-z cmd-backspace");
    assert_eq!(it.ids_to_delete(), [Value::Int32(2)]);
}

#[gpui::test]
fn undo_waits_until_the_rows_are_read(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[1]), "7");
    it.type_in((0, &[1]), "1");
    assert_eq!(it.changes(), 0);
    it.world.database.rows.holds.send_replace(true);
    it.press("cmd-r cmd-z");
    assert_eq!(it.changes(), 0);
    assert!(it.read(|view, _| view.notice.is_some()));
    it.world.database.rows.holds.send_replace(false);
    it.wait_until_read();
    it.press("cmd-z");
    assert_eq!((it.changes(), it.rows()), (0, it.stored()));
}

/// The second order has a conflict.
fn with_conflict(cx: &mut TestAppContext) -> Opened<'_> {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "mine");
    it.store(|rows| rows[1][3] = text("theirs"));
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it
}

#[gpui::test]
fn a_conflict_is_resolved_only_after_what_is_typed(cx: &mut TestAppContext) {
    let mut it = with_conflict(cx);
    it.select(2, &[3]);
    it.press("enter");
    it.cx.simulate_input("typed");
    it.store(|rows| rows.insert(0, order(9)));
    it.act(|view, (window, cx)| view.resolve(Resolution::Theirs, (window, cx)));
    it.wait_until_read();
    assert!(it.read(|view, _| view.editing.is_none() && view.conflict.is_none()));
    assert_eq!(it.changes(), 1);
    it.save();
    it.wait_until_saved();
    let change = ("note", Value::Null, text("typed"));
    assert_eq!(it.saved().last(), Some(&updated(3, change)));
}

#[gpui::test]
fn what_is_no_value_holds_up_the_conflict(cx: &mut TestAppContext) {
    let mut it = with_conflict(cx);
    it.select(2, &[1]);
    it.press("enter cmd-a");
    it.cx.simulate_input("many");
    it.act(|view, (window, cx)| view.resolve(Resolution::Theirs, (window, cx)));
    assert!(it.read(|view, _| view.editing.is_some() && view.conflict.is_some()));
}

#[gpui::test]
fn a_row_changed_again_is_compared_again(cx: &mut TestAppContext) {
    let mut it = with_conflict(cx);
    it.select(1, &[1]);
    it.press("enter cmd-a");
    it.cx.simulate_input("8");
    it.store(|rows| rows[1][1] = Value::Int32(9));
    it.act(|view, (window, cx)| {
        view.conflict.as_mut().unwrap().found.pick((0, Pick::Mine));
        view.resolve(Resolution::Mine, (window, cx));
    });
    assert!(it.read(|view, _| view.conflict.is_none() && view.notice.is_some()));
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    let clashes = it.read(|view, _| view.conflict.clone().unwrap().found.clashes().len());
    assert_eq!(clashes, 2);
}
