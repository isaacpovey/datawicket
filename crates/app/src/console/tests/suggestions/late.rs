//! What happens when the text, the names or the connection change while an answer is on its way.

use datawicket_core::engine::Language;

use super::*;
use crate::{
    complete::{CatalogChanged, Known},
    console::SEARCHED_BYTES,
    sidebar::person,
};

fn opened_tables(open: &mut Open<'_>) -> (Arc<Mutex<Vec<String>>>, gpui::Subscription) {
    let opened = Arc::new(Mutex::new(vec![]));
    let subscription = open.cx.update(|_, cx| {
        let opened = Arc::clone(&opened);
        cx.subscribe(&open.console, move |_, query: &OpenQuery, _| {
            opened.lock().unwrap().push(query.text.clone());
        })
    });
    (opened, subscription)
}

#[gpui::test]
fn text_that_grows_too_long_closes_the_list(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    let typed = "\nselect * from ";
    let comment = "-".repeat(SEARCHED_BYTES - typed.len() - "or".len());
    open.write(&format!("{comment}{typed}"));
    open.type_and_wait("or");

    open.cx.simulate_input("d");
    assert_eq!(open.suggested(), None);
    open.cx.simulate_keystrokes("tab");
    assert!(open.text().trim_end().ends_with("select * from ord"));
}

#[gpui::test]
fn names_that_come_first_are_in_the_first_list(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.write("select * from or");
    open.console.update(open.cx, |console, cx| {
        let completion = console.completion.clone();
        completion.update(cx, |completion, cx| completion.ask(Reason::Asked, cx));
        let names = console.link.as_ref().unwrap().names.clone();
        names.update(cx, |names, cx| {
            names.known = Known::new(shop::data(), Language::Sql);
            cx.emit(CatalogChanged);
        });
    });
    assert_eq!(open.wait_for_list()[0], "orders");
}

#[gpui::test]
fn a_click_before_a_switch_opens_nothing(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Development]);
    *world.database.names.lock().unwrap() = Some(shop::data());
    let mut open = open(&world, "", cx);
    let [first, second] = [0, 1].map(|position| world.connections[position].id);
    for connection in [second, first] {
        open.console
            .update(open.cx, |console, cx| console.switch_to(connection, cx));
        open.connect();
    }
    let (opened, _subscription) = opened_tables(&mut open);
    open.write("select 1 from orders, stores");
    let [orders, stores] = ["select 1 from or", "select 1 from orders, st"]
        .map(|before| open.position_of(before.len()));

    open.console.update(open.cx, |console, cx| {
        let completion = console.completion.clone();
        completion.update(cx, |completion, cx| completion.open_table_at(orders, cx));
        console.switch_to(second, cx);
        console.open_table(shop::table("public.refunds"), cx);
        console.switch_to(first, cx);
    });
    open.wait_for_table("stores");
    open.cx.simulate_click(stores, Modifiers::command());
    wait_until(open.cx, |_| {
        let opened = opened.lock().unwrap();
        opened.contains(&"select * from shop.public.stores".to_owned())
    });
    assert_eq!(opened.lock().unwrap().len(), 1);
}

/// The names in the console, as if they had just been loaded again.
fn names_change(console: &Console, cx: &mut App) {
    let names = console.link.as_ref().unwrap().names.clone();
    names.update(cx, |_, cx| cx.emit(CatalogChanged));
}

#[gpui::test]
fn other_names_end_what_the_pointer_found(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    open.write("select status from orders");
    let status = open.position_of("select st".len());
    let nowhere = open.position_of("select status f".len());
    let is_shown = |console: &Console, cx: &App| console.completion.read(cx).pointed().is_some();
    let console = open.console.clone();
    open.cx.simulate_mouse_move(status, None, Modifiers::none());
    wait_until(open.cx, |cx| console.read_with(cx, is_shown));
    console.update(open.cx, |console, cx| names_change(console, cx));
    assert!(!console.read_with(open.cx, is_shown));

    // Now with the lookup still on its way.
    open.cx
        .simulate_mouse_move(nowhere, None, Modifiers::none());
    open.cx.simulate_mouse_move(status, None, Modifiers::none());
    console.update(open.cx, |console, cx| names_change(console, cx));
    open.cx.executor().advance_clock(Duration::from_secs(1));
    open.cx.run_until_parked();
    assert!(!console.read_with(open.cx, is_shown));
}

#[gpui::test]
fn names_are_loaded_again_when_the_connection_was_closed_meanwhile(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    world.database.holds_names.send_replace(true);
    open.write("select 1");
    open.run_all();
    open.wait_for_end();
    wait_until(open.cx, |_| world.database.holds_names.receiver_count() > 0);

    let mut names = shop::data();
    names.objects.truncate(1);
    names.objects[0].object = shop::table("public.gift_cards");
    *world.database.names.lock().unwrap() = Some(names);
    let services = open.console.read_with(open.cx, |it, _| it.services.clone());
    let (connections, key) = (services.connections, person(world.connections[0].id));
    connections.close(key);
    world.block_on(connections.open(key)).unwrap();
    world.database.holds_names.send_replace(false);
    open.wait_for_table("gift_cards");
}

#[gpui::test]
fn a_switch_ends_what_the_pointer_found(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Development]);
    *world.database.names.lock().unwrap() = Some(shop::data());
    let mut open = open(&world, "", cx);
    open.connect();
    open.write("select status from orders");
    let status = open.position_of("select st".len());
    open.cx.simulate_mouse_move(status, None, Modifiers::none());
    let is_shown = |console: &Console, cx: &App| console.completion.read(cx).pointed().is_some();
    let console = open.console.clone();
    wait_until(open.cx, |cx| console.read_with(cx, is_shown));

    let second = world.connections[1].id;
    open.console
        .update(open.cx, |console, cx| console.switch_to(second, cx));
    assert!(!open.console.read_with(open.cx, is_shown));
}
