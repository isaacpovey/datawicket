use std::{collections::BTreeSet, time::Duration};

use datawicket_core::{
    engine::Returned,
    operation::{Operation, Risk},
};
use gpui::{TestAppContext, VisualTestContext};
use gpui_component::Root;

use super::{panel::Finished, *};
use crate::actions;

struct Open<'a> {
    panel: Entity<OperationsPanel>,
    cx: &'a mut VisualTestContext,
}

fn open(cx: &mut TestAppContext) -> Open<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let mut shown = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(OperationsPanel::new);
        panel.focus_handle(cx).focus(window, cx);
        shown = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    Open {
        panel: shown.unwrap(),
        cx,
    }
}

fn operation(summary: &str) -> Operation {
    Operation {
        summary: summary.to_owned(),
        source: format!("db.{summary}"),
        risk: Risk::Read,
        objects: vec![],
        traits: BTreeSet::new(),
    }
}

fn found(id: i32) -> Finished {
    let document = Value::Document(vec![("_id".to_owned(), Value::Int32(id))]);
    Finished {
        affected: None,
        took: Duration::from_millis(1),
        returned: Some(Returned {
            count: 1,
            values: vec![document],
        }),
    }
}

impl Open<'_> {
    fn start(&mut self, index: usize, summary: &str) {
        self.panel.update(self.cx, |panel, cx| {
            panel.start((index, operation(summary)), cx);
        });
    }

    fn finish(&mut self, index: usize) {
        let finished = found(i32::try_from(index).unwrap());
        self.panel
            .update(self.cx, |panel, cx| panel.finish((index, finished), cx));
    }

    fn ran(&mut self, indexes: std::ops::Range<usize>, summary: &str) {
        for index in indexes {
            self.start(index, summary);
            self.finish(index);
        }
    }

    fn opened(&mut self) -> Option<usize> {
        self.panel
            .read_with(self.cx, |panel, _| Some(panel.shown_operation()?.operation))
    }

    fn line_count(&mut self) -> usize {
        self.panel.update(self.cx, |panel, _| panel.lines().len())
    }
}

#[gpui::test]
fn the_keyboard_opens_an_operation_and_goes_back(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.ran(0..1, "find carts");
    open.ran(1..3, "findOne users");
    open.cx.simulate_keystrokes("down down enter");
    assert_eq!(open.opened(), Some(1));
    // The arrows now belong to what it returned
    open.cx.simulate_keystrokes("down down");
    assert_eq!(open.opened(), Some(1));
    open.cx.simulate_keystrokes("escape");
    assert_eq!(open.opened(), None);
    open.cx.simulate_keystrokes("down enter");
    assert_eq!(open.opened(), Some(2), "the selection stayed where it was");
}

#[gpui::test]
fn the_ones_that_were_only_counted_can_be_shown(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.ran(0..50, "findOne users");
    assert_eq!(open.line_count(), 5);
    open.cx
        .simulate_keystrokes("down down down down down enter");
    assert_eq!(open.line_count(), 50);
    assert_eq!(open.opened(), None);
    open.cx.simulate_keystrokes("enter");
    assert_eq!(open.opened(), Some(4), "the first one that was hidden");
}

#[gpui::test]
fn a_selection_stays_on_its_operation_while_lines_come_and_go(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.ran(0..4, "findOne users");
    // Listed only while it runs
    open.start(4, "findOne users");
    open.start(5, "find carts");
    open.cx.simulate_keystrokes("down down down down down down");
    open.finish(4);
    open.finish(5);
    open.cx.simulate_keystrokes("enter");
    assert_eq!(open.opened(), Some(5));
}

#[gpui::test]
fn an_operation_that_is_open_shows_what_it_returns_once_it_ends(cx: &mut TestAppContext) {
    let mut open = open(cx);
    open.start(0, "find carts");
    open.cx.simulate_keystrokes("down enter");
    let returned = |open: &mut Open| {
        open.panel.read_with(open.cx, |panel, cx| {
            let opened = panel.shown_operation().unwrap();
            opened.returned.read(cx).root().clone()
        })
    };
    assert_eq!(returned(&mut open), Value::Array(vec![]));
    // The keyboard is in the tree that has nothing yet
    open.cx.simulate_keystrokes("down");
    open.finish(0);
    let expected = found(0).returned.unwrap().values;
    assert_eq!(returned(&mut open), Value::Array(expected));
    open.cx.simulate_keystrokes("down");
    let has_details = open.panel.read_with(open.cx, |panel, cx| {
        Tree::details(&panel.shown_operation().unwrap().returned, cx).is_some()
    });
    assert!(has_details, "the first document is selected");
}
