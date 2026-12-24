use std::{collections::BTreeSet, sync::Arc};

use datawicket_core::{
    catalog::{CompletionData, CompletionObject, Field, PathKind, TypeShare},
    connection::{Connection, ConnectionId, Environment},
};
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::Connections;
use datawicket_store::{
    Catalog, Catalogs, History, HistoryEntry, Item, QueryName, RunOutcome, SavedField, SavedObject,
    SavedQueries, SavedQuery, SavedQueryId,
};
use time::OffsetDateTime;

use super::{
    connections::{Opened, open, open_on, table},
    *,
};
use crate::{
    sidebar::{EditedConnection, person, tests::Status},
    test_world::{FakeDatabase, press_at_once, with_postgres::Server},
};

impl Opened<'_> {
    /// What the palette lists. `None` while it is not there.
    fn found(&mut self) -> Option<Vec<String>> {
        self.shell.read_with(self.cx, |shell, cx| {
            Some(shell.palette.as_ref()?.palette.read(cx).listed())
        })
    }

    #[track_caller]
    pub fn wait_for_found(&mut self, expected: &[&str]) {
        let expected = expected.iter().map(|row| (*row).to_owned()).collect();
        self.wait_for(Self::found, &Some(expected));
    }

    pub fn search(&mut self, words: &str) {
        self.cx.simulate_keystrokes("cmd-k");
        self.cx.simulate_input(words);
    }

    /// Text and connection of every console, in order.
    pub fn consoles(&mut self) -> Vec<(String, Option<ConnectionId>)> {
        let layout = self.layout.borrow();
        let tabs = layout.tabs.iter();
        tabs.map(|tab| (tab.text.to_string(), tab.connection))
            .collect()
    }

    pub fn connection(&mut self, name: &str) -> ConnectionId {
        match self.item(name) {
            Item::Connection(id) => id,
            Item::Folder(_) => panic!("{name} is a folder"),
        }
    }

    pub fn save_query(&mut self, query: SavedQuery) {
        let queries = SavedQueries::new(self.store.clone());
        let name = query.name.clone();
        self.runtime.block_on(queries.add(query)).unwrap();
        let is_known = |it: &mut Self| {
            it.shell.read_with(it.cx, |shell, cx| {
                let known = shell.services.queries.read(cx);
                known.all.iter().any(|query| query.name == name)
            })
        };
        self.wait_for(is_known, &true);
    }
}

pub fn query_on(connection: Option<ConnectionId>) -> SavedQuery {
    SavedQuery {
        id: SavedQueryId::generate(),
        connection,
        name: "Revenue by month".to_owned(),
        source: "select month, sum(total) from orders".to_owned(),
        updated_at: OffsetDateTime::UNIX_EPOCH,
    }
}

fn orders() -> SavedObject {
    SavedObject {
        object: table("orders").object,
        fields: vec![SavedField {
            path: vec!["status".to_owned()],
            types: vec!["text".to_owned()],
        }],
    }
}

/// "shop", which was open before the last quit, and "activity", which never was.
fn open_with_orders(cx: &mut TestAppContext) -> Opened<'_> {
    let world = World::new(&[Environment::Production]);
    let catalog = Catalog {
        connection: world.connections[0].id,
        objects: vec![orders()],
        fetched_at: OffsetDateTime::UNIX_EPOCH,
    };
    let catalogs = Catalogs::new(world.store.clone());
    world.block_on(catalogs.save(catalog)).unwrap();
    *world.database.catalog.lock().unwrap() = vec![table("customers"), table("orders")];
    open_on(world, "activity", cx)
}

#[gpui::test]
fn a_closed_connection_is_searched_without_opening_it(cx: &mut TestAppContext) {
    let mut it = open_with_orders(cx);
    it.search("ord");
    it.wait_for_found(&["orders*", "orders.status"]);
    assert_eq!(it.statuses(), [Status::Closed, Status::Closed]);

    it.cx.simulate_keystrokes("enter");
    let rows = ["activity", "shop", "- customers", "- orders*"];
    it.wait_for_rows(&rows);
    assert_eq!(it.found(), None);
    assert_eq!(it.consoles(), []);
}

#[gpui::test]
fn a_table_that_is_gone_does_not_take_the_selection_later(cx: &mut TestAppContext) {
    let mut it = open_with_orders(cx);
    *it.database.catalog.lock().unwrap() = vec![table("customers")];
    it.search("ord");
    it.wait_for_found(&["orders*", "orders.status"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity", "shop*", "- customers"]);

    it.database.catalog.lock().unwrap().push(table("orders"));
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity", "shop*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity", "shop*", "- customers", "- orders"]);
}

#[gpui::test]
fn closing_a_connection_ends_the_wait_for_its_table(cx: &mut TestAppContext) {
    let mut it = open_with_orders(cx);
    it.database.is_slow.send_replace(true);
    it.search("ord");
    it.wait_for_found(&["orders*", "orders.status"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for(Opened::found, &None);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity", "shop*"]);
    it.database.is_slow.send_replace(false);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity", "shop*", "- customers", "- orders"]);
}

#[gpui::test]
fn a_table_opens_in_a_console_that_runs_nothing(cx: &mut TestAppContext) {
    let mut it = open_with_orders(cx);
    let shop = it.connection("shop");
    it.search("prod orders");
    it.wait_for_found(&["orders*", "orders.status"]);
    it.cx.simulate_keystrokes("cmd-enter");
    it.cx.run_until_parked();
    assert_eq!(it.consoles(), [(String::new(), Some(shop))]);
    assert_eq!(it.database.sources(), [""; 0]);
    it.cx.simulate_input("select 1");
    assert_eq!(it.consoles()[0].0, "select 1");
}

/// What a server answers about one table with a column "status".
pub fn names_of(name: &str) -> CompletionData {
    CompletionData {
        objects: vec![CompletionObject {
            object: table(name).object,
            fields: vec![Field {
                path: vec!["status".to_owned()],
                types: vec![TypeShare {
                    name: "text".to_owned(),
                    share: 1.,
                }],
                nullable: false,
                default: None,
                in_primary_key: false,
                presence: 1.,
                path_kind: PathKind::OneField,
                mixed: None,
                examples: vec![Value::Text("paid".to_owned())],
                range: None,
                allowed_values: vec!["paid".to_owned()],
                comment: None,
            }],
            sampled_documents: None,
        }],
        ..CompletionData::default()
    }
}

impl Opened<'_> {
    fn saved_names(&mut self) -> Vec<SavedObject> {
        let catalogs = Catalogs::new(self.store.clone());
        let known = self.shell.read_with(self.cx, |shell, cx| {
            let connections = shell.services.known.read(cx).tree.connections.iter();
            connections.map(|it| it.id).collect::<Vec<_>>()
        });
        let saved = known.into_iter().filter_map(|id| {
            let loading = catalogs.load(id);
            self.runtime.block_on(loading).unwrap()
        });
        saved.flat_map(|it| it.objects).collect()
    }

    fn connections(&mut self) -> Connections {
        self.shell
            .read_with(self.cx, |shell, _| shell.services.connections.clone())
    }

    pub fn open_session(&mut self, id: ConnectionId) {
        let connections = self.connections();
        let opening = connections.open(person(id));
        self.runtime.block_on(opening).unwrap();
    }

    /// Saves other settings, as the form does.
    fn edit(&mut self, id: ConnectionId, edit: impl FnOnce(&mut Connection)) {
        let update = async {
            let before = self.saved.store.load(id).await.unwrap();
            let mut now = before.clone();
            edit(&mut now);
            let edited = EditedConnection {
                before,
                now,
                password: None,
            };
            self.saved.clone().update(edited).await.unwrap();
        };
        self.runtime.block_on(update);
    }
}

#[gpui::test]
fn opening_a_connection_keeps_its_names_for_the_next_time(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    *it.database.names.lock().unwrap() = Some(names_of("orders"));
    it.search("stat");
    it.wait_for_found(&[]);
    it.cx.simulate_keystrokes("escape down enter");
    it.wait_for(Opened::saved_names, &vec![orders()]);
    it.search("stat");
    it.wait_for_found(&["orders.status*"]);
}

#[gpui::test]
fn another_database_does_not_have_the_names_of_the_one_before(cx: &mut TestAppContext) {
    let mut it = open_with_orders(cx);
    let shop = it.connection("shop");
    it.edit(shop, |shop| shop.name = "shop two".to_owned());
    it.wait_for_outline("activity\nshop two");
    it.search("orders");
    it.wait_for_found(&["orders*", "orders.status"]);
    it.edit(shop, |shop| {
        shop.target.database = Some("archive".to_owned())
    });
    it.wait_for_found(&[]);
    it.wait_for(Opened::saved_names, &vec![]);
}

/// "shop" while its server takes its time to answer with the names of "orders".
fn open_while_names_are_on_their_way(cx: &mut TestAppContext) -> (Opened<'_>, ConnectionId) {
    let mut it = open("shop", cx);
    let shop = it.connection("shop");
    it.database.holds_names.send_replace(true);
    *it.database.names.lock().unwrap() = Some(names_of("orders"));
    it.open_session(shop);
    it.wait_for(names_on_their_way, &1);
    (it, shop)
}

fn names_on_their_way(it: &mut Opened) -> usize {
    it.database.holds_names.receiver_count()
}

#[gpui::test]
fn names_on_their_way_from_the_database_before_are_dropped(cx: &mut TestAppContext) {
    let (mut it, shop) = open_while_names_are_on_their_way(cx);
    it.edit(shop, |shop| {
        shop.target.database = Some("archive".to_owned());
    });
    it.wait_for(names_on_their_way, &0);
    it.database.holds_names.send_replace(false);
    it.search("status");
    it.wait_for_found(&[]);

    *it.database.names.lock().unwrap() = Some(names_of("carts"));
    it.open_session(shop);
    it.wait_for_found(&["carts.status*"]);
}

#[gpui::test]
fn names_are_fetched_again_for_a_connection_that_was_closed_meanwhile(cx: &mut TestAppContext) {
    let (mut it, shop) = open_while_names_are_on_their_way(cx);
    *it.database.names.lock().unwrap() = Some(names_of("carts"));
    it.connections().close(person(shop));
    it.open_session(shop);
    it.database.holds_names.send_replace(false);
    it.search("status");
    it.wait_for_found(&["carts.status*"]);
}

#[gpui::test]
fn names_are_fetched_again_when_somebody_changed_them(cx: &mut TestAppContext) {
    let mut it = open("shop", cx);
    let shop = it.connection("shop");
    *it.database.names.lock().unwrap() = Some(names_of("orders"));
    it.open_session(shop);
    it.search("status");
    it.wait_for_found(&["orders.status*"]);

    *it.database.names.lock().unwrap() = Some(names_of("carts"));
    it.shell.read_with(it.cx, |shell, cx| {
        shell.services.names.read(cx).fetch_again(shop);
    });
    it.wait_for_found(&["carts.status*"]);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn tables_and_columns_of_postgres_are_found(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start("18"));
    let tables = "create table orders (id int, status text);
        create view order_totals as select id as order_id from orders";
    runtime.block_on(server.execute(tables));
    let world = World::with_engine(
        vec![server.connection()],
        (
            Arc::new(FakeDatabase::default()),
            Arc::new(PostgresEngine::default()),
        ),
    );
    let mut it = open_on(world, "", cx);
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["shop*", "- order_totals", "- orders"]);
    it.search("order");
    it.wait_for_found(&[
        "orders*",
        "order_totals",
        "order_totals.order_id",
        "orders.id",
        "orders.status",
    ]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["shop", "- order_totals", "- orders*"]);
}

#[gpui::test]
fn the_keyboard_goes_back_to_where_it_was(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-t");
    for (leave, text) in [("escape", "1"), ("cmd-k", "2")] {
        it.search("orders");
        it.cx.simulate_keystrokes(leave);
        assert_eq!(it.found(), None);
        it.cx.simulate_input(text);
    }
    assert_eq!(it.consoles()[0].0, "12");
}

#[gpui::test]
fn the_search_leaves_when_the_keyboard_does(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.search("act");
    it.cx.deactivate_window();
    it.cx.update(|window, _| window.activate_window());
    it.cx.run_until_parked();
    it.wait_for_found(&["activity*"]);
    it.cx.simulate_keystrokes("tab");
    assert_eq!(it.found(), None);
}

#[gpui::test]
fn the_other_tabs_are_listed_first(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    for text in ["select 1", "select 2", "select 3"] {
        it.cx.simulate_keystrokes("cmd-t");
        it.cx.simulate_input(text);
    }
    it.cx.simulate_keystrokes("cmd-2 cmd-k");
    it.wait_for_found(&["select 1*", "select 3", "activity"]);
    it.cx.simulate_keystrokes("down enter");
    assert_eq!(it.layout.borrow().active_tab, 2);
    assert_eq!(it.consoles().len(), 3);
}

#[gpui::test]
fn return_never_opens_what_was_found_for_other_words(cx: &mut TestAppContext) {
    let mut it = open("activity\nshop", cx);
    it.search("> new query");
    it.wait_for_found(&["New Query*"]);
    press_at_once(it.cx, "cmd-a s h o p enter");
    it.wait_for_found(&["shop*"]);
    assert_eq!(it.consoles(), []);
    press_at_once(it.cx, "cmd-a a c t cmd-enter");
    it.wait_for_found(&["activity*"]);
    assert_eq!(it.consoles(), []);
}

#[gpui::test]
fn the_selection_stays_on_its_result_when_the_list_changes(cx: &mut TestAppContext) {
    let mut it = open("activity\norders\nshop", cx);
    let activity = it.connection("activity");
    it.cx.simulate_keystrokes("cmd-k");
    it.wait_for_found(&["activity*", "orders", "shop"]);
    it.cx.simulate_keystrokes("down");
    it.runtime
        .block_on(it.saved.clone().delete(activity))
        .unwrap();
    it.wait_for_found(&["orders*", "shop"]);
}

#[gpui::test]
fn the_selection_stays_on_a_query_that_gets_another_name(cx: &mut TestAppContext) {
    let mut it = open("", cx);
    let queries = ["Orders a", "Orders b"].map(|name| SavedQuery {
        name: name.to_owned(),
        ..query_on(None)
    });
    for query in &queries {
        it.save_query(query.clone());
    }
    it.search("orders");
    it.wait_for_found(&["Orders a*", "Orders b"]);
    let name = QueryName {
        name: "Orders of last month".to_owned(),
        connection: None,
    };
    let saved = SavedQueries::new(it.store.clone());
    let renamed = saved.rename(queries[0].id, name);
    it.runtime.block_on(renamed).unwrap();
    it.wait_for_found(&["Orders b", "Orders of last month*"]);
}

impl Opened<'_> {
    pub fn record_run(&mut self, (connection, source): (ConnectionId, &str)) {
        let entry = HistoryEntry {
            connection,
            agent: None,
            source: source.to_owned(),
            started_at: OffsetDateTime::now_utc(),
            took: std::time::Duration::from_millis(42),
            rows: 3,
            outcome: RunOutcome::Succeeded,
            may_have_changed: false,
        };
        let history = History::new(self.store.clone());
        self.runtime.block_on(history.record(entry)).unwrap();
    }
}

#[gpui::test]
fn long_queries_that_start_the_same_are_all_found(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let activity = it.connection("activity");
    let start = format!("select {} from orders", "total, ".repeat(40));
    for end in ["where paid", "where late", "where paid"] {
        it.record_run((activity, &format!("{start} {end}")));
    }
    it.search("sel tot");
    it.wait_for(|it| it.found().map(|rows| rows.len()), &Some(2));
}

#[gpui::test]
fn a_query_that_was_run_opens_whole_and_does_not_run(cx: &mut TestAppContext) {
    let mut it = open("activity\nshop", cx);
    let shop = it.connection("shop");
    let source = format!("select {} from orders", "total, ".repeat(400));
    it.record_run((shop, &source));
    it.search("sel tot");
    it.wait_for(|it| it.found().map(|rows| rows.len()), &Some(1));
    it.cx.simulate_keystrokes("enter");
    it.wait_for(Opened::consoles, &vec![(source, Some(shop))]);
    assert_eq!(it.database.sources(), [""; 0]);
}

#[gpui::test]
fn a_saved_query_without_a_connection_asks_for_one(cx: &mut TestAppContext) {
    let mut it = open("activity\nshop/\n  orders", cx);
    let orders = it.connection("orders");
    let query = query_on(None);
    it.save_query(query.clone());
    it.search("revenue");
    it.wait_for_found(&["Revenue by month*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_found(&["activity*", "orders"]);
    it.cx.simulate_input("ord");
    it.wait_for_found(&["orders*"]);
    it.cx.simulate_keystrokes("enter");
    let expected = [(query.source, Some(orders))];
    assert_eq!(it.consoles(), expected);

    // It is open already.
    it.cx.simulate_keystrokes("cmd-0");
    it.search("revenue");
    it.cx.simulate_keystrokes("enter");
    assert_eq!((it.found(), it.consoles()), (None, expected.into()));
    assert_eq!(it.database.sources(), [""; 0]);
}

/// Search itself, going to a tab, which has a row of its own, and half of "Show or Hide Details".
const NO_COMMAND: [&str; 3] = [
    "datawicket::SearchOrJump",
    "datawicket::GoToTab",
    "datawicket::ShowDetails",
];

/// What the app handles where the keyboard is, without moving around in lists and boxes.
fn handled(cx: &mut VisualTestContext) -> BTreeSet<&'static str> {
    let actions = cx.update(|window, cx| window.available_actions(cx));
    let names = actions.iter().map(|action| action.name());
    names
        .filter(|name| name.starts_with("datawicket::"))
        .filter(|name| !NO_COMMAND.contains(name))
        .collect()
}

#[gpui::test]
fn everything_the_app_can_do_now_is_a_command(cx: &mut TestAppContext) {
    let it = open("activity", cx);
    for place in ["cmd-0", "cmd-t", "cmd-,"] {
        it.cx.simulate_keystrokes(place);
        let handled = handled(it.cx);
        it.cx.simulate_keystrokes("cmd-k");
        let commands = it.shell.read_with(it.cx, |shell, cx| {
            let palette = shell.palette.as_ref().unwrap().palette.read(cx);
            let commands = palette.commands().iter();
            commands
                .map(|command| (command.action.name(), command.shortcut.clone()))
                .collect::<Vec<_>>()
        });
        let listed: BTreeSet<_> = commands.iter().map(|(name, _)| *name).collect();
        assert_eq!(handled.difference(&listed).count(), 0, "{handled:?}");
        assert!(commands.contains(&("datawicket::NewQuery", Some("⌘T".into()))));
        assert_eq!(
            listed.contains("datawicket::RunStatement"),
            place == "cmd-t"
        );
        it.cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn a_command_acts_on_what_had_the_keyboard(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("down");
    it.search("> dupl");
    it.wait_for_found(&["Duplicate Connection*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_outline("activity\nactivity copy");
}
