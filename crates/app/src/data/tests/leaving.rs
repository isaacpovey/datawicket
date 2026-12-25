use super::*;
use crate::structure::Remedy;

#[gpui::test]
fn other_rows_are_read_only_after_a_yes(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.type_in((0, &[3]), "mine");
    let asks = it.asks();
    it.press("cmd-r");
    it.refuse();
    it.filter("id is Int32(1)");
    it.refuse();
    it.act(|view, (window, cx)| view.sort_by_column(0, (window, cx)));
    it.refuse();
    it.let_answers_come();
    assert_eq!((it.asks(), it.changes()), (asks, 1));
    assert_eq!(it.rows()[0][3], text("mine"));

    it.press("cmd-r");
    it.agree();
    it.wait_until_read();
    assert_eq!((it.asks(), it.changes()), (asks + 1, 0));
    assert_eq!(it.rows()[0][3], Value::Null);
}

#[gpui::test]
fn what_is_being_typed_is_not_lost_either(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.select(0, &[3]);
    it.press("enter");
    it.cx.simulate_input("half a");
    it.act(|view, (window, cx)| view.refresh((window, cx)));
    it.refuse();
    assert!(it.read(|view, _| view.editing.is_some()));
}

#[gpui::test]
fn a_yes_that_comes_after_a_save_loses_nothing(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.type_in((0, &[3]), "mine");
    it.act(|view, (window, cx)| view.refresh((window, cx)));
    assert!(it.is_asked());
    it.world.database.rows.holds_saves.send_replace(true);
    it.act(|view, (window, cx)| view.save((window, cx)));
    it.agree();
    assert_eq!(it.changes(), 1);
    it.world.database.rows.holds_saves.send_replace(false);
    it.wait_until_saved();
    assert_eq!(it.stored()[0][3], text("mine"));
}

#[gpui::test]
fn changes_never_reach_another_server(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.type_in((0, &[3]), "mine");
    it.change_connection(|it| it.target.database = Some("archive".to_owned()));
    it.wait_for(|view| view.trouble.is_some());
    // They are still there to be read and copied.
    assert_eq!(it.rows()[0][3], text("mine"));
    it.save();
    it.let_answers_come();
    assert_eq!(it.saved(), []);
    it.act(|view, (window, cx)| view.put_right(&Remedy::Reconnect, (window, cx)));
    it.refuse();
    assert_eq!(it.changes(), 1);

    // Back where they came from, they can be saved.
    it.change_connection(|_| {});
    it.wait_for(|view| view.whereabouts == Whereabouts::Here);
    it.save();
    it.wait_until_saved();
    assert_eq!(it.stored()[0][3], text("mine"));
}

#[gpui::test]
fn a_save_goes_on_after_the_tab_is_closed(cx: &mut TestAppContext) {
    let mut it = open_orders(3, cx);
    it.type_in((0, &[3]), "mine");
    it.world.database.rows.holds_saves.send_replace(true);
    it.save();
    let rows = &it.world.database.rows;
    wait_until(it.cx, |_| !rows.saved.lock().unwrap().is_empty());
    let Opened {
        world, view, cx, ..
    } = it;
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    world.database.rows.holds_saves.send_replace(false);
    let rows = &world.database.rows.rows;
    wait_until(cx, |_| rows.lock().unwrap()[0][3] == text("mine"));
}
