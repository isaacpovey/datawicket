//! What the sidebar lists after a script changed the tables.

use datawicket_core::{connection::ConnectionId, engine::EngineError};

use super::{
    connections::{Opened, open, table},
    search::names_of,
    *,
};
use crate::sidebar::{person, tests::Status};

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
        let ran = self.database.sources().len();
        self.cx.simulate_keystrokes("cmd-enter");
        self.wait_for(|it| it.database.sources().len(), &(ran + 1));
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
fn a_server_that_does_not_list_its_tables_again_says_why(cx: &mut TestAppContext) {
    let (mut it, orders) = open_with(&["carts", "customers"], cx);
    let refused = EngineError::Unsupported("tables".to_owned());
    *it.database.catalog_fails.lock().unwrap() = Some(refused);
    it.run_on(orders, "call rename_carts");
    it.wait_for(|it| it.rows()[2].starts_with("  (Failed"), &true);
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
