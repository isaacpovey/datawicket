use std::time::Duration;

use datawicket_core::connection::{AgentId, Connection, Environment};
use datawicket_store::HistoryEntry;
use gpui::{TestAppContext, VisualTestContext};
use gpui_component::Root;
use time::OffsetDateTime;

use super::*;
use crate::{
    actions,
    test_world::{World, press_and_release, wait_until},
};

/// The latest one is last, and the only one on "activity".
fn runs(world: &World) -> [HistoryEntry; 4] {
    let run = |(number, source): (i64, &str)| HistoryEntry {
        connection: world.connections[0].id,
        agent: None,
        source: source.to_owned(),
        started_at: OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(number),
        took: Duration::from_millis(42),
        rows: 3,
        outcome: RunOutcome::Succeeded,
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
#[track_caller]
fn wait_for_runs(page: &Entity<HistoryPage>, expected: &str, cx: &mut VisualTestContext) {
    let listed = |page: &HistoryPage| -> String {
        let runs = page.listed().iter();
        runs.filter_map(|run| run.excerpt.chars().find(char::is_ascii_digit))
            .collect()
    };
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
