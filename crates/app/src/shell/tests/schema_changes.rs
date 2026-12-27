//! What the sidebar lists after a script changed the tables.

use std::{cell::RefCell, rc::Rc};

use datawicket_core::{connection::ConnectionId, engine::EngineError};

use super::{
    connections::{Opened, open, table},
    search::names_of,
    *,
};
use crate::{
    palette::{KnownNames, SchemaChanged},
    sidebar::{person, tests::Status},
};

const SAVED: &str = "
shop/
  orders
activity
";

impl Opened<'_> {
    fn has_tables(&mut self, names: &[&str]) {
        *self.database.catalog.lock().unwrap() = names.iter().map(|name| table(name)).collect();
    }

    /// In a tab of its own.
    fn run_on(&mut self, connection: ConnectionId, source: &str) {
        self.shell.update_in(self.cx, |shell, window, cx| {
            shell.open_text((connection, source), (window, cx));
        });
        enable_console_writes(self.cx);
        let ran = self.database.sources().len();
        self.cx.simulate_keystrokes("cmd-enter");
        self.wait_for(|it| it.database.sources().len(), &(ran + 1));
    }

    /// Which connections may have other tables now, from here on.
    fn follow_changes(&mut self) -> Rc<RefCell<Vec<ConnectionId>>> {
        let changes = Rc::<RefCell<Vec<_>>>::default();
        let seen = Rc::clone(&changes);
        let names = self
            .shell
            .read_with(self.cx, |shell, _| shell.services.names.clone());
        self.cx.update(|_, cx| {
            let follow = move |_: Entity<KnownNames>, SchemaChanged(id): &_, _: &mut App| {
                seen.borrow_mut().push(*id)
            };
            cx.subscribe(&names, follow).detach();
        });
        changes
    }

    fn catalogs_on_their_way(&mut self) -> usize {
        self.database.holds_catalog.receiver_count()
    }
}

/// "orders" with these tables, and the second one selected.
fn open_with<'a>(tables: &[&str], cx: &'a mut TestAppContext) -> (Opened<'a>, ConnectionId) {
    let mut it = open(SAVED, cx);
    it.has_tables(tables);
    it.cx.simulate_keystrokes("down down enter");
    it.wait_for(|it| it.rows().len(), &(3 + tables.len()));
    it.cx.simulate_keystrokes("down down");
    let orders = it.connection("orders");
    (it, orders)
}

#[gpui::test]
fn the_sidebar_lists_the_tables_as_a_script_left_them(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    it.has_tables(&["baskets", "carts", "customers"]);
    it.run_on(orders, "call add_baskets");
    it.wait_for_rows(&[
        "v shop 1",
        "  orders",
        "  - baskets",
        "  - carts",
        "  - customers*",
        "activity",
    ]);

    it.has_tables(&["baskets", "carts"]);
    it.run_on(orders, "drop table customers");
    it.wait_for_rows(&[
        "v shop 1",
        "  orders",
        "  - baskets",
        "  - carts",
        "activity*",
    ]);
}

#[gpui::test]
fn a_list_on_its_way_from_before_the_change_is_asked_for_again(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let activity = it.connection("activity");
    it.has_tables(&["carts"]);
    it.database.holds_catalog.send_replace(true);
    it.cx.simulate_keystrokes("down enter");
    it.wait_for(Opened::catalogs_on_their_way, &1);

    it.has_tables(&["baskets"]);
    it.run_on(activity, "call rename_carts");
    it.database.holds_catalog.send_replace(false);
    it.wait_for_rows(&["activity*", "- baskets"]);
}

#[gpui::test]
fn changes_while_it_is_listing_make_it_list_once_more(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    let changes = it.follow_changes();
    it.database.holds_catalog.send_replace(true);
    for (ran, tables) in [["baskets"], ["orders"], ["returns"]].iter().enumerate() {
        it.has_tables(tables);
        it.run_on(orders, "call rename_a_table");
        it.wait_for(|_| changes.borrow().len(), &(ran + 1));
        it.wait_for(Opened::catalogs_on_their_way, &1);
    }
    assert_eq!(*it.database.catalogs_asked.lock().unwrap(), 2);
    it.database.holds_catalog.send_replace(false);
    it.wait_for(|it| it.rows()[2].clone(), &"  - returns".to_owned());
    it.cx.run_until_parked();
    assert_eq!(*it.database.catalogs_asked.lock().unwrap(), 3);
}

#[gpui::test]
fn a_connection_that_closes_meanwhile_is_not_opened_again(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    it.has_tables(&["baskets"]);
    it.database.holds_catalog.send_replace(true);
    it.run_on(orders, "call rename_carts");
    it.wait_for(Opened::catalogs_on_their_way, &1);
    it.connections().close(person(orders));
    it.database.holds_catalog.send_replace(false);
    it.wait_for(|it| it.rows()[2].clone(), &"  - baskets".to_owned());
    assert_eq!(it.statuses(), [Status::Closed, Status::Closed]);
    assert_eq!(*it.database.connects.lock().unwrap(), 1);
}

#[gpui::test]
fn a_connection_that_is_lost_meanwhile_keeps_its_list(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    let before = it.rows();
    *it.database.catalog_fails.lock().unwrap() = Some(EngineError::Lost);
    it.run_on(orders, "call rename_carts");
    it.wait_for(|it| matches!(it.statuses()[0], Status::Failed(_)), &true);
    it.cx.run_until_parked();
    assert_eq!(it.rows(), before);
    assert_eq!(*it.database.connects.lock().unwrap(), 1);
}

#[gpui::test]
fn a_list_that_cannot_be_refreshed_stays_and_its_connection_says_why(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    let before = it.rows();
    let refused = EngineError::Unsupported("tables".to_owned());
    *it.database.catalog_fails.lock().unwrap() = Some(refused);
    it.run_on(orders, "call rename_carts");
    it.wait_for(|it| matches!(it.statuses()[0], Status::Failed(_)), &true);
    assert_eq!(it.rows(), before);

    // Return on the connection tries again.
    it.cx.simulate_keystrokes("cmd-0 up up enter");
    it.wait_for(|it| *it.database.catalogs_asked.lock().unwrap(), &3);
    it.cx.run_until_parked();
    assert!(matches!(it.statuses()[0], Status::Failed(_)));
    assert_eq!(it.rows().len(), before.len());

    *it.database.catalog_fails.lock().unwrap() = None;
    it.cx.simulate_keystrokes("enter");
    it.wait_for(|it| it.statuses()[0].clone(), &Status::Open);
    assert_eq!(it.rows().len(), before.len());
}

#[gpui::test]
fn a_list_stays_when_its_connection_cannot_be_opened_again(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    let before = it.rows().len();
    *it.database.catalog_fails.lock().unwrap() = Some(EngineError::Lost);
    it.run_on(orders, "call rename_carts");
    it.wait_for(|it| matches!(it.statuses()[0], Status::Failed(_)), &true);
    *it.database.refuses.lock().unwrap() = Some(EngineError::SignInRefused);
    let connects = *it.database.connects.lock().unwrap();
    it.cx.simulate_keystrokes("cmd-0 up up enter");
    it.wait_for(|it| *it.database.connects.lock().unwrap(), &(connects + 1));
    it.wait_for(|it| matches!(it.statuses()[0], Status::Failed(_)), &true);
    it.cx.run_until_parked();
    assert_eq!(it.rows().len(), before);
}

#[gpui::test]
fn the_tables_of_another_database_go_when_a_connection_is_edited(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    it.has_tables(&["elsewhere"]);
    it.edit(orders, |orders| {
        orders.name = "sales".to_owned();
        orders.read_only = true;
    });
    it.wait_for(|it| it.rows()[1].clone(), &"  sales".to_owned());
    assert_eq!(it.rows()[2], "  - carts");
    assert_eq!(*it.database.catalogs_asked.lock().unwrap(), 1);

    let refused = EngineError::Unsupported("tables".to_owned());
    *it.database.catalog_fails.lock().unwrap() = Some(refused);
    it.edit(orders, |orders| {
        orders.target.database = Some("archive".to_owned());
    });
    it.wait_for(|it| it.rows()[2].starts_with("  (Failed"), &true);
    assert_eq!(it.rows().len(), 4);
}

#[gpui::test]
fn a_first_list_that_fails_says_why_in_its_place(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let refused = EngineError::Unsupported("tables".to_owned());
    *it.database.catalog_fails.lock().unwrap() = Some(refused);
    it.cx.simulate_keystrokes("down enter");
    it.wait_for(|it| it.rows().last().unwrap().starts_with("(Failed"), &true);
    assert_eq!(it.statuses(), [Status::Open]);
}

#[gpui::test]
fn a_connection_that_is_folded_up_stays_so(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    it.cx.simulate_keystrokes("left left");
    assert_eq!(it.rows()[1..], ["  orders*", "activity"]);
    it.has_tables(&["baskets"]);
    *it.database.names.lock().unwrap() = Some(names_of("baskets"));
    it.run_on(orders, "call rename_carts");
    // The change was announced by then.
    it.wait_for(|it| it.saved_names().len(), &1);
    assert_eq!(it.rows()[1..], ["  orders*", "activity"]);
    it.cx.simulate_keystrokes("cmd-0 enter");
    it.wait_for(|it| it.rows()[2].clone(), &"  - baskets".to_owned());
}
