use std::{cell::Cell, rc::Rc};

use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_component::Root;

use super::*;
use crate::{actions, test_world::wait_until};

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn cart(number: usize) -> Value {
    let field = |name: &str, value| (name.to_owned(), value);
    Value::Document(vec![
        field("_id", text(&number.to_string())),
        field(
            "shipping",
            Value::Document(vec![field("country", text("DE"))]),
        ),
    ])
}

fn show(root: Value, cx: &mut TestAppContext) -> (Entity<Tree>, &mut VisualTestContext) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let mut shown = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let tree = cx.new(|cx| Tree::new(Shared::new(Arc::new(root), cx), cx));
        tree.focus_handle(cx).focus(window, cx);
        shown = Some(tree.clone());
        Root::new(tree, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    (shown.unwrap(), cx)
}

fn selected(tree: &Entity<Tree>, cx: &mut VisualTestContext) -> Option<Vec<usize>> {
    tree.read_with(cx, |tree, _| tree.selected.clone().map(|path| path.0))
}

#[gpui::test]
fn the_keyboard_walks_opens_and_closes(cx: &mut TestAppContext) {
    let (tree, cx) = show(Value::Array((0..5).map(cart).collect()), cx);
    for (key, expected) in [
        ("down", &[0][..]),
        ("right", &[0, 0]),
        ("down", &[0, 1]),
        ("right", &[0, 1]),
        ("right", &[0, 1, 0]),
        ("left", &[0, 1]),
        ("left", &[0, 1]),
        ("left", &[0]),
        ("left", &[0]),
        ("down", &[1]),
        ("left", &[1]),
        ("left", &[1]),
        ("cmd-down", &[4]),
        ("alt-right", &[4]),
        ("cmd-down", &[4, 1, 0]),
        ("cmd-up", &[0]),
    ] {
        cx.simulate_keystrokes(key);
        assert_eq!(selected(&tree, cx).as_deref(), Some(expected), "{key}");
    }
}

#[gpui::test]
fn closing_a_node_selects_it_when_something_inside_was_selected(cx: &mut TestAppContext) {
    let (tree, cx) = show(Value::Array(vec![cart(0)]), cx);
    cx.simulate_keystrokes("down alt-right");
    cx.simulate_keystrokes("cmd-down");
    assert_eq!(selected(&tree, cx), Some(vec![0, 1, 0]));
    tree.update(cx, |tree, cx| tree.toggle(&NodePath(vec![0]), cx));
    assert_eq!(selected(&tree, cx), Some(vec![0]));
}

#[gpui::test]
fn a_node_that_is_closed_in_the_meantime_stays_closed(cx: &mut TestAppContext) {
    let (tree, cx) = show(Value::Array(vec![cart(0)]), cx);
    cx.simulate_keystrokes("down");
    tree.update(cx, |tree, cx| {
        tree.unfold_everything_below(cx);
        tree.fold_up(cx);
    });
    cx.run_until_parked();
    let fold = tree.read_with(cx, |tree, _| {
        tree.outline.fold(tree.root(), &NodePath(vec![0]))
    });
    assert_eq!(fold, Fold::Closed);
}

#[gpui::test]
fn space_asks_for_the_details_of_the_document(cx: &mut TestAppContext) {
    let (tree, cx) = show(Value::Array(vec![cart(0)]), cx);
    let asked = Rc::new(Cell::new(0));
    let counted = Rc::clone(&asked);
    cx.update(|_, cx| {
        cx.on_action(move |_: &actions::ShowDetails, _| counted.set(counted.get() + 1));
    });
    cx.simulate_keystrokes("down down space");
    assert_eq!(asked.get(), 1);
    cx.update(|_, cx| assert!(Tree::details(&tree, cx).is_some()));
}

#[gpui::test]
fn what_is_selected_is_copied(cx: &mut TestAppContext) {
    let (_, cx) = show(Value::Array(vec![cart(0)]), cx);
    cx.simulate_keystrokes("down down down cmd-c");
    let copied =
        |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|copied| copied.text());
    wait_until(cx, |cx| copied(cx).is_some());
    assert_eq!(copied(cx).unwrap(), r#"{ country: "DE" }"#);
}

#[gpui::test]
fn what_cannot_be_copied_is_said(cx: &mut TestAppContext) {
    let field = |name: &str| (name.to_owned(), Value::Null);
    let (tree, cx) = show(Value::Document(vec![field("a"), field("1")]), cx);
    cx.simulate_keystrokes("down cmd-c");
    let has_problem =
        |cx: &mut VisualTestContext| tree.read_with(cx, |tree, _| tree.problem.is_some());
    wait_until(cx, |cx| has_problem(cx));
    cx.simulate_keystrokes("down");
    assert!(!has_problem(cx));
}
