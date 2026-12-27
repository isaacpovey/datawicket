use super::*;
use crate::grid::RowMark;

#[gpui::test]
fn a_value_is_typed_in_its_place_and_taken_back(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "call first");
    assert_eq!(it.rows()[1][3], text("call first"));
    let marks = it.read(|view, _| row_marks(view.changes.now()));
    assert_eq!(
        marks.into_iter().collect::<Vec<_>>(),
        [(1, RowMark::Changed([vec![3]].into()))]
    );
    it.wait_for_plan();
    assert_eq!(it.stored()[1][3], Value::Null);
    it.press("cmd-z");
    assert_eq!(it.rows()[1], order(2));
    assert_eq!(it.changes(), 0);
    it.wait_for_plan();
}

#[gpui::test]
fn what_is_not_a_value_is_not_taken(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[1]), "many");
    let has_said_why = |view: &DataView, cx: &App| {
        let editing = view.editing.as_ref().unwrap();
        editing.editor.read(cx).problem().is_some()
    };
    assert!(it.read(has_said_why));
    it.cx.simulate_input("s");
    assert!(!it.read(has_said_why));
    // Nothing else can be done with it either.
    it.act(|view, (window, cx)| view.save((window, cx)));
    it.let_answers_come();
    assert_eq!(it.saved(), []);
    it.press("escape");
    assert!(it.read(|view, _| view.editing.is_none() && !view.has_unsaved()));
}

#[gpui::test]
fn a_click_elsewhere_takes_what_was_typed(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    for (typed, is_taken) in [("many", false), ("7", true)] {
        it.select(0, &[1]);
        it.press("enter cmd-a");
        it.cx.simulate_input(typed);
        it.select(1, &[1]);
        assert_eq!(it.read(|view, _| view.editing.is_none()), is_taken);
        it.press("escape");
    }
    assert_eq!(it.rows()[0][1], Value::Int32(7));
}

#[gpui::test]
fn one_of_the_allowed_values_is_picked(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.select(0, &[2]);
    it.press("enter");
    it.press("down");
    it.press("enter");
    assert_eq!(it.rows()[0][2], text("paid"));
}

#[gpui::test]
fn null_is_not_an_empty_text(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    // Opened and closed, a null stays one.
    it.select(0, &[3]);
    it.press("enter enter");
    assert_eq!(it.changes(), 0);
    it.type_in((0, &[3]), "x");
    it.type_in((1, &[3]), "x");
    it.select(0, &[3]);
    it.press("enter cmd-a backspace enter");
    assert_eq!(it.rows()[0][3], text(""));
    it.select(1, &[3]);
    it.press("alt-backspace");
    assert_eq!(it.rows()[1][3], Value::Null);
    assert_eq!(it.changes(), 1);
}

#[gpui::test]
fn rows_are_added_copied_and_deleted(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.select(1, &[0]);
    it.press("cmd-d");
    let copy = it.rows()[0].clone();
    assert!(is_no_value(&copy[0]));
    assert_eq!(copy[1..], order(2)[1..]);
    it.act(|view, (window, cx)| view.add_row((window, cx)));
    assert_eq!(it.rows().len(), 5);
    assert!(it.rows()[0].iter().all(is_no_value));
    it.select(4, &[0]);
    it.press("cmd-backspace");
    let marks = it.read(|view, _| row_marks(view.changes.now()));
    assert_eq!(
        marks.into_iter().collect::<Vec<_>>(),
        [(0, RowMark::New), (1, RowMark::New), (4, RowMark::Deleted)]
    );
    // What will be deleted cannot be changed first.
    it.press("enter");
    assert!(it.read(|view, _| view.editing.is_none() && view.notice.is_some()));
    it.select(0, &[0]);
    it.press("cmd-backspace");
    assert_eq!(it.rows().len(), 4);
    assert_eq!(it.changes(), 2);
}

#[gpui::test]
fn an_edit_stays_with_its_row_when_more_come(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    it.type_in((150, &[3]), "mine");
    it.act(|view, (window, cx)| view.add_row((window, cx)));
    let held = it.read(|view, _| view.shown.as_ref().unwrap().held);
    it.go_to_end();
    it.wait_for(|view| view.shown.as_ref().unwrap().held > held);
    let rows = it.rows();
    assert_eq!(rows[151][..1], [Value::Int32(151)]);
    assert_eq!(rows[151][3], text("mine"));
    assert_eq!(rows[201][0], Value::Int32(201));
}

#[gpui::test]
fn production_is_read_only_until_somebody_allows_writes(cx: &mut TestAppContext) {
    let world = world(Environment::Production, 3);
    let mut it = open_ready(world, table("orders"), cx);
    it.select(0, &[3]);
    it.press("enter");
    assert!(it.read(|view, _| view.editing.is_none()));
    assert_eq!(
        it.read(|view, _| view.notice.as_ref().map(|it| it.offer)),
        Some(Offer::AllowWrites)
    );
    it.act(|view, (window, cx)| view.toggle_access((window, cx)));
    it.press("enter");
    assert!(it.read(|view, _| view.editing.is_some()));
}

#[gpui::test]
fn a_table_without_a_key_says_why_it_cannot_be_changed(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 3);
    let mut fields = orders().fields;
    fields[0].in_primary_key = false;
    *world.database.details.lock().unwrap() = vec![detail(table("orders"), fields)];
    let mut it = open_ready(world, table("orders"), cx);
    assert_eq!(it.read(|view, _| view.key()), Err(CannotEdit::NoKey));
    for keys in ["enter", "alt-backspace", "cmd-backspace", "cmd-d"] {
        it.select(0, &[3]);
        it.act(|view, _| view.notice = None);
        it.press(keys);
        assert!(it.read(|view, _| view.notice.is_some() && !view.has_unsaved()));
    }
}

#[gpui::test]
fn return_is_offered_only_where_it_edits(cx: &mut TestAppContext) {
    let world = world(Environment::Production, 3);
    let mut it = open_ready(world, table("orders"), cx);
    let can_edit = |it: &mut Opened<'_>| it.read(DataView::can_edit_selected);
    it.select(1, &[2]);
    assert!(!can_edit(&mut it));
    it.act(|view, (window, cx)| view.toggle_access((window, cx)));
    assert!(can_edit(&mut it));
    it.press("cmd-backspace");
    assert!(!can_edit(&mut it));
    it.press("cmd-z");
    assert!(can_edit(&mut it));
}

#[gpui::test]
fn a_value_that_is_too_long_offers_no_editor(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 2);
    let long = "a".repeat(300 * 1024);
    world.database.rows.rows.lock().unwrap()[0][3] = text(&long);
    let mut it = open_ready(world, table("orders"), cx);
    for (row, can_edit) in [(0, false), (1, true)] {
        it.select(row, &[3]);
        assert_eq!(it.read(DataView::can_edit_selected), can_edit);
        it.press("enter");
        assert_eq!(it.read(|view, _| view.editing.is_some()), can_edit);
        it.press("escape");
    }
    // It can still go away.
    it.select(0, &[3]);
    it.press("alt-backspace");
    assert_eq!(it.rows()[0][3], Value::Null);
}

#[gpui::test]
fn a_locked_connection_cannot_be_made_writable_in_the_grid(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 3);
    let mut saved = world.connections[0].clone();
    saved.read_only = true;
    world.save(saved);
    let mut it = open_ready(world, table("orders"), cx);
    assert_eq!(it.read(|view, _| view.access), Access::ReadOnly);
    it.act(DataView::toggle_access);
    assert_eq!(it.read(|view, _| view.access), Access::ReadOnly);
    for keys in ["enter", "alt-backspace", "cmd-backspace", "cmd-d"] {
        it.select(0, &[3]);
        it.press(keys);
        assert_eq!(
            it.read(|view, _| view.notice.as_ref().map(|it| it.offer)),
            Some(Offer::Nothing)
        );
        assert!(!it.read(|view, _| view.has_unsaved()));
    }
    it.act(DataView::add_row);
    assert!(!it.read(|view, _| view.has_unsaved()));
}

#[gpui::test]
fn locking_an_open_connection_keeps_the_draft_but_prevents_saving(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "draft");
    it.change_connection(|saved| saved.read_only = true);
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    it.act(DataView::toggle_access);
    it.save();
    it.let_answers_come();
    assert_eq!(it.rows()[0][3], text("draft"));
    assert!(it.saved().is_empty());
    assert_eq!(it.read(|view, _| view.access), Access::ReadOnly);
    it.act(|view, args| view.put_right(&crate::structure::Remedy::Reconnect, args));
    it.agree();
    it.wait_until_read();
    assert_eq!(it.read(|view, _| view.access), Access::ReadOnly);
}
