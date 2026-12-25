use std::{cell::RefCell, rc::Rc, time::Duration};

use datawicket_core::connection::{AgentId, Connection, Environment};
use datawicket_store::HistoryEntry;
use gpui::{TestAppContext, VisualTestContext};
use gpui_component::Root;
use time::OffsetDateTime;

use super::*;
use crate::{
    actions,
    test_world::{World, press_and_release, press_at_once, wait_until},
};

/// The latest one is last, and the only one on "activity".
fn runs(world: &World) -> [HistoryEntry; 4] {
    let run = |(number, source): (i64, &str)| HistoryEntry {
        connection: world.connections[0].id,
        agent: None,
        database: None,
        source: source.to_owned(),
        started_at: OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(number),
        took: Duration::from_millis(42),
        rows: 3,
        outcome: RunOutcome::Succeeded,
        may_have_changed: false,
    };
    [
        run((1, "select 1 from orders")),
        HistoryEntry {
            outcome: RunOutcome::Failed,
            ..run((2, "select 2 from orders"))
        },
        HistoryEntry {
            agent: Some(AgentId::generate()),
            ..run((3, "select 3 from orders"))
        },
        HistoryEntry {
            connection: world.connections[1].id,
            ..run((4, "select 4 from carts"))
        },
    ]
}

fn record(world: &World, runs: impl IntoIterator<Item = HistoryEntry>) {
    let history = History::new(world.store.clone());
    for run in runs {
        world.block_on(history.record(run)).unwrap();
    }
}

fn open<'a>(
    world: &World,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryPage>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let mut page = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let content = cx.new(|cx| HistoryPage::new(services, (window, cx)));
        page = Some(content.clone());
        Root::new(content, window, cx)
    });
    let page = page.unwrap();
    cx.update(|window, cx| {
        window.activate_window();
        page.focus_handle(cx).focus(window, cx);
    });
    (page, cx)
}

/// The number in every query, latest first.
fn listed(page: &HistoryPage) -> String {
    let runs = page.listed().iter();
    runs.filter_map(|run| run.excerpt.chars().find(char::is_ascii_digit))
        .collect()
}

#[track_caller]
fn wait_for_runs(page: &Entity<HistoryPage>, expected: &str, cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| listed(page)) == expected
    });
}

/// "shop" and "activity".
fn two_connections() -> World {
    let world = World::new(&[Environment::Production, Environment::Development]);
    world.save(Connection {
        name: "activity".to_owned(),
        ..world.connections[1].clone()
    });
    world
}

#[gpui::test]
fn typing_filters_the_runs(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    cx.simulate_input("ORDERS sel");
    wait_for_runs(&page, "321", cx);
}

#[gpui::test]
fn the_keyboard_reaches_every_filter(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    let mut choose = |to: &str, keys: &str, expected: &str| {
        cx.simulate_keystrokes(to);
        press_and_release(cx, "enter");
        cx.simulate_keystrokes(keys);
        wait_for_runs(&page, expected, cx);
    };
    // Any connection, activity, shop.
    choose("tab", "down down enter", "4");
    choose("", "down down down enter", "321");
    // Any outcome, succeeded, failed.
    choose("tab", "down down down enter", "2");
    choose("", "down enter", "321");
    // Everyone, you, agents.
    choose("tab tab", "", "21");
    choose("tab", "", "3");
}

#[gpui::test]
fn a_new_run_appears_by_itself(cx: &mut TestAppContext) {
    let world = two_connections();
    let [first, second, ..] = runs(&world);
    record(&world, [first]);
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "1", cx);
    record(&world, [second]);
    wait_for_runs(&page, "21", cx);
}

#[gpui::test]
fn return_opens_the_selected_run(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    let mut opened = cx.events(&page);
    cx.simulate_keystrokes("down down enter");
    let expected = page.read_with(cx, |page, _| Target::Run(page.listed()[2].id));
    assert_eq!(opened.try_recv().unwrap().target, expected);
}

#[gpui::test]
fn a_new_run_does_not_move_the_selection_to_another_one(cx: &mut TestAppContext) {
    let world = two_connections();
    let [first, second, third, last] = runs(&world);
    record(&world, [first, second, third]);
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "321", cx);
    let mut opened = cx.events(&page);
    cx.simulate_keystrokes("down");
    let selected = page.read_with(cx, |page, _| Target::Run(page.listed()[1].id));
    record(&world, [last]);
    wait_for_runs(&page, "4321", cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(opened.try_recv().unwrap().target, selected);
}

#[gpui::test]
fn return_never_opens_a_run_that_was_found_for_other_words(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    let mut opened = cx.events(&page);
    press_at_once(cx, "2 enter");
    wait_for_runs(&page, "2", cx);
    assert!(opened.try_recv().is_err());
    let expected = page.read_with(cx, |page, _| Target::Run(page.listed()[0].id));
    cx.simulate_keystrokes("enter");
    assert_eq!(opened.try_recv().unwrap().target, expected);
}

#[gpui::test]
fn deleting_the_chosen_connection_lists_every_run_again(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    cx.simulate_keystrokes("down down enter");
    wait_for_runs(&page, "4", cx);
    let activity = world.connections[1].id;
    world.block_on(world.saved().delete(activity)).unwrap();
    wait_for_runs(&page, "4321", cx);
}

#[gpui::test]
fn one_search_runs_at_a_time_and_then_only_the_newest(cx: &mut TestAppContext) {
    let world = two_connections();
    record(&world, runs(&world));
    let (page, cx) = open(&world, cx);
    wait_for_runs(&page, "4321", cx);
    let could_open = Rc::new(RefCell::new(vec![]));
    let _notified = cx.update(|_, cx| {
        let could_open = Rc::clone(&could_open);
        cx.observe(&page, move |page, cx| {
            let page = page.read(cx);
            if page.cursor.selected().is_some() {
                could_open.borrow_mut().push(listed(page));
            }
        })
    });
    press_at_once(cx, "c a r t s");
    let searched = page.read_with(cx, |page, _| {
        page.loading.as_ref().unwrap().filter.words.clone()
    });
    assert_eq!(searched, ["c"]);
    wait_for_runs(&page, "4", cx);
    assert!(page.read_with(cx, |page, _| page.loading.is_none()));
    assert_eq!(*could_open.borrow(), ["4"]);
}
