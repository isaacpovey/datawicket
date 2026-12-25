use datawicket_core::engine::EngineError;

use super::*;
use crate::data::{conflict::Pick, resolving::Resolution};

impl Opened<'_> {
    fn found(&mut self) -> Option<conflict::Found> {
        self.read(|view, _| Some(view.conflict.as_ref()?.found.clone()))
    }

    /// Somebody else gives an order another note.
    fn note_elsewhere(&self, id: i32, note: &str) {
        self.store(|rows| {
            let row = rows.iter_mut().find(|row| row[0] == Value::Int32(id));
            row.unwrap()[3] = text(note);
        });
    }

    fn resolve(&mut self, resolution: Resolution) {
        self.act(|view, (window, cx)| view.resolve(resolution, (window, cx)));
    }
}

#[gpui::test]
fn changes_are_saved_and_the_rows_read_again(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "call first");
    it.save();
    it.wait_until_saved();
    let change = ("note", Value::Null, text("call first"));
    assert_eq!(it.saved(), [updated(1, change)]);
    assert_eq!(it.stored()[0][3], text("call first"));
    assert_eq!(it.rows(), it.stored());
    assert!(!it.read(|view, _| view.has_unsaved()));
    assert_eq!(it.asks(), 2);
    // There is nothing left to save or to take back.
    it.press("cmd-s cmd-z");
    assert_eq!(it.saved().len(), 1);
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn a_row_that_leaves_the_filter_is_not_lost_without_a_word(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.filter("status is Text(\"pending\")");
    it.wait_until_read();
    it.select(0, &[2]);
    it.press("enter");
    it.press("down enter");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.ids(), [2, 3].map(Value::Int32));
    assert!(it.notice().contains("1 row"));
}

/// The filter could not be read, so the rows from before are still there.
fn with_failed_filter(it: &mut Opened<'_>) {
    *it.world.database.rows.refuses.lock().unwrap() = Some(EngineError::Lost);
    it.filter("customer_id is Int32(3)");
    it.wait_for(|view| view.trouble.is_some());
}

#[gpui::test]
fn a_save_reads_again_what_is_on_screen(cx: &mut TestAppContext) {
    let mut it = open_orders(5, cx);
    with_failed_filter(&mut it);
    it.type_in((0, &[3]), "call first");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.asked_with().last(), Some(&None));
    assert_eq!(it.rows(), it.stored());

    // So does a conflict that leaves nothing to save.
    with_failed_filter(&mut it);
    it.type_in((0, &[3]), "mine");
    it.note_elsewhere(1, "theirs");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.resolve(Resolution::Theirs);
    it.wait_until_read();
    assert_eq!(it.asked_with().last(), Some(&None));
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn production_asks_once_more_before_saving(cx: &mut TestAppContext) {
    let world = world(Environment::Production, 3);
    let mut it = open_ready(world, table("orders"), cx);
    it.act(|view, (window, cx)| view.toggle_access((window, cx)));
    it.type_in((0, &[3]), "call first");
    it.save();
    it.refuse();
    it.wait_for(|view| view.saving.is_none());
    assert_eq!(it.saved(), []);
    assert_eq!(it.changes(), 1);
    it.save();
    it.agree();
    it.wait_until_saved();
    assert_eq!(it.saved().len(), 1);
}

#[gpui::test]
fn a_save_is_sent_once(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "call first");
    it.world.database.rows.holds_saves.send_replace(true);
    it.save();
    it.save();
    // Nothing can change under it.
    it.select(1, &[3]);
    it.press("alt-backspace cmd-z cmd-backspace enter");
    assert_eq!(it.changes(), 1);
    it.world.database.rows.holds_saves.send_replace(false);
    it.wait_until_saved();
    assert_eq!(it.saved().len(), 1);
}

#[gpui::test]
fn a_failed_save_keeps_the_changes(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "call first");
    *it.world.database.rows.refuses_save.lock().unwrap() = Some(EngineError::Lost);
    it.save();
    it.wait_for(|view| view.saving.is_none());
    assert_eq!(it.changes(), 1);
    assert_eq!(it.rows()[0][3], text("call first"));
    assert!(it.read(|view, _| view.notice.is_some()));
}

#[gpui::test]
fn what_was_saved_before_a_failure_is_not_sent_again(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "one");
    it.type_in((1, &[3]), "two");
    // The first is in, and the second is not.
    it.note_elsewhere(1, "one");
    *it.world.database.rows.refuses_save.lock().unwrap() = Some(EngineError::PartlySaved {
        saved: 1,
        error: Box::new(EngineError::Lost),
    });
    it.save();
    it.wait_for(|view| view.saving.is_none());
    assert_eq!(it.changes(), 1);
    assert!(it.notice().starts_with("1 of 2 changes were saved."));
    let marks = it.read(|view, _| row_marks(view.changes.now()));
    assert_eq!(marks.into_keys().collect::<Vec<_>>(), [1]);
    // It would have to be read again first.
    it.select(0, &[3]);
    it.press("enter");
    assert!(it.read(|view, _| view.editing.is_none()));
    it.save();
    it.wait_until_saved();
    let last = it.saved().pop();
    assert_eq!(last, Some(updated(2, ("note", Value::Null, text("two")))));
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn a_conflict_does_not_hide_what_was_saved_before_it(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "one");
    it.type_in((1, &[3]), "two");
    it.note_elsewhere(1, "one");
    it.note_elsewhere(2, "theirs");
    *it.world.database.rows.refuses_save.lock().unwrap() = Some(EngineError::PartlySaved {
        saved: 1,
        error: Box::new(EngineError::EditConflict { edit: 1 }),
    });
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    assert_eq!(it.notice(), "1 of 2 changes were saved.");
    it.resolve(Resolution::Mine);
    it.save();
    it.wait_until_saved();
    assert_eq!(it.saved().len(), 3);
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn a_conflict_without_a_difference_can_be_saved_again(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "mine");
    let conflict = EngineError::EditConflict { edit: 0 };
    *it.world.database.rows.refuses_save.lock().unwrap() = Some(conflict);
    it.save();
    it.wait_for(|view| view.saving.is_none());
    assert_eq!((it.found(), it.changes()), (None, 1));
    assert!(it.read(|view, _| view.notice.is_some()));
}

#[gpui::test]
fn both_changed_the_same_field(cx: &mut TestAppContext) {
    for (pick, expected) in [(Pick::Mine, "mine"), (Pick::Now, "theirs")] {
        let mut it = open_orders(3, cx);
        it.type_in((1, &[3]), "mine");
        it.note_elsewhere(2, "theirs");
        it.save();
        it.wait_for(|view| view.conflict.is_some());
        let found = it.found().unwrap();
        let [clash] = found.clashes() else {
            panic!("one field differs");
        };
        assert_eq!(
            (&clash.now, &clash.mine),
            (&Some(text("theirs")), &Some(text("mine")))
        );
        it.act(|view, (_, cx)| {
            view.conflict.as_mut().unwrap().found.pick((0, pick));
            cx.notify();
        });
        it.resolve(Resolution::Mine);
        it.save();
        it.wait_until_saved();
        assert_eq!(it.stored()[1][3], text(expected));
        assert_eq!(it.rows(), it.stored());
    }
}

#[gpui::test]
fn what_somebody_else_made_can_be_kept(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "mine");
    it.note_elsewhere(2, "theirs");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.resolve(Resolution::Theirs);
    it.wait_until_read();
    assert_eq!(it.changes(), 0);
    assert_eq!(it.rows()[1][3], text("theirs"));
}

#[gpui::test]
fn a_row_that_is_gone_leaves_nothing_to_save(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "mine");
    it.type_in((2, &[3]), "other");
    it.store(|rows| {
        rows.remove(1);
    });
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    assert_eq!(it.found(), Some(conflict::Found::Gone));
    it.resolve(Resolution::Theirs);
    assert_eq!(it.changes(), 1);
    it.save();
    it.wait_until_saved();
    assert_eq!(it.ids(), [1, 3].map(Value::Int32));
    assert_eq!(it.stored()[1][3], text("other"));
}

#[gpui::test]
fn a_changed_row_is_not_deleted_before_somebody_saw_it(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.select(1, &[0]);
    it.press("cmd-backspace");
    it.note_elsewhere(2, "keep this");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    assert_eq!(it.stored().len(), 3);
    assert_eq!(it.rows()[1][3], Value::Null);
    it.resolve(Resolution::Mine);
    it.save();
    it.wait_until_saved();
    assert_eq!(it.ids(), [1, 3].map(Value::Int32));
}

#[gpui::test]
fn changes_to_different_fields_go_together(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    // A deletion looks at the whole row, and an update only at the fields it changes.
    it.type_in((1, &[3]), "mine");
    it.store(|rows| rows[1][2] = text("paid"));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.stored()[1][2..], [text("paid"), text("mine")]);
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn only_what_was_shown_is_saved(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "one");
    it.wait_for_plan();
    // Before the server can say what the second change needs.
    it.select(1, &[3]);
    it.act(|view, (window, cx)| {
        view.change(
            |changes| changes.delete(&[(changes::RowId::Loaded(2), order(3).into())]),
            (window, cx),
        );
        view.save((window, cx));
    });
    it.let_answers_come();
    assert_eq!((it.saved().len(), it.changes()), (0, 2));
    assert!(it.read(|view, _| view.notice.is_some()));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.saved().len(), 2);
}

/// With the question whether to save on production still open.
fn asked_about_production(cx: &mut TestAppContext) -> Opened<'_> {
    let world = world(Environment::Production, 3);
    let mut it = open_ready(world, table("orders"), cx);
    it.act(|view, (window, cx)| view.toggle_access((window, cx)));
    it.type_in((0, &[3]), "call first");
    it.save();
    wait_until(it.cx, has_question);
    it
}

#[gpui::test]
fn the_question_goes_away_once_the_tab_is_read_only(cx: &mut TestAppContext) {
    let mut it = asked_about_production(cx);
    it.act(|view, (window, cx)| view.toggle_access((window, cx)));
    wait_until(it.cx, |cx| !has_question(cx));
    it.let_answers_come();
    assert_eq!((it.saved(), it.changes()), (vec![], 1));
    assert!(it.read(|view, _| view.saving.is_none()));
}

#[gpui::test]
fn the_question_goes_away_once_the_connection_leads_elsewhere(cx: &mut TestAppContext) {
    let mut it = asked_about_production(cx);
    it.change_connection(|it| it.target.database = Some("archive".to_owned()));
    it.wait_for(|view| view.trouble.is_some());
    wait_until(it.cx, |cx| !has_question(cx));
    it.let_answers_come();
    assert_eq!((it.saved(), it.changes()), (vec![], 1));
    assert!(it.read(|view, _| view.saving.is_none()));
}

#[gpui::test]
fn changes_that_cannot_be_put_into_words_are_not_sent(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    *it.world.database.rows.refuses_plan.lock().unwrap() = Some(EngineError::Lost);
    it.type_in((0, &[3]), "call first");
    it.wait_for_plan();
    assert!(it.read(|view, _| view.planned.problem().is_some()));
    // Saving asks for the words again, and sends nothing before they are there to read.
    it.save();
    it.let_answers_come();
    assert_eq!(it.saved(), []);
    assert!(it.read(|view, _| view.planned.problem().is_none()));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.saved().len(), 1);
}

#[gpui::test]
fn what_each_field_should_hold_is_picked_with_the_keyboard(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((1, &[3]), "mine");
    it.note_elsewhere(2, "theirs");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    let picked = |it: &mut Opened<'_>| match it.found() {
        Some(conflict::Found::Changed { clashes, .. }) => clashes[0].pick,
        _ => panic!("both changed it"),
    };
    assert_eq!(picked(&mut it), Pick::Mine);
    // It is the first thing after the rows.
    it.act(|view, (window, cx)| view.focus_handle(cx).focus(window, cx));
    for (key, expected) in [("space", Pick::Now), ("enter", Pick::Mine)] {
        press_and_release(it.cx, "tab");
        press_and_release(it.cx, key);
        assert_eq!(picked(&mut it), expected);
    }
}
