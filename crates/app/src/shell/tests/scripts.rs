use std::sync::Arc;

use datawicket_core::{
    catalog::{CatalogObject, Field, MixedTypes, ObjectDetail, ObjectKind, ObjectRef},
    connection::{ConnectionId, Environment},
};
use datawicket_store::{Catalog, Catalogs, SavedObject, SavedQueries, SavedQuery};
use time::OffsetDateTime;

use super::{
    connections::{Opened, open_on},
    search::{names_of, query_on},
    *,
};
use crate::test_world::script_connection;

fn carts() -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Collection,
        path: ["archive", "carts"].map(str::to_owned).to_vec(),
    }
}

/// "shop" runs scripts, and "activity" statements.
fn open_with_scripts(cx: &mut TestAppContext) -> (Opened<'_>, ConnectionId) {
    let world = World::of(vec![script_connection(Environment::Production)]);
    let carts = carts();
    let catalog = Catalog {
        connection: world.connections[0].id,
        objects: vec![SavedObject {
            object: carts,
            fields: vec![],
        }],
        fetched_at: OffsetDateTime::UNIX_EPOCH,
    };
    let catalogs = Catalogs::new(world.store.clone());
    world.block_on(catalogs.save(catalog)).unwrap();
    let mut it = open_on(world, "activity", cx);
    let shop = it.connection("shop");
    (it, shop)
}

#[gpui::test]
fn a_collection_opens_in_a_console_on_its_database(cx: &mut TestAppContext) {
    let (mut it, shop) = open_with_scripts(cx);
    it.search("carts");
    it.wait_for_found(&["carts*"]);
    it.cx.simulate_keystrokes("cmd-enter");
    it.cx.run_until_parked();
    assert_eq!(it.consoles(), [(String::new(), Some(shop))]);
    let database = it.layout.borrow().tabs[0].database.clone();
    assert_eq!(database.as_deref(), Some("archive"));
    assert_eq!(it.database.sources(), [""; 0]);
}

#[gpui::test]
fn a_click_finds_the_documents_with_the_rarer_type(cx: &mut TestAppContext) {
    let (mut it, _) = open_with_scripts(cx);
    let carts = super::structure::with_key(carts());
    let mixed = MixedTypes {
        usual: "number".to_owned(),
        others: vec!["string".to_owned()],
        missed: 0.1,
    };
    let total = Field {
        path: vec!["total".to_owned()],
        mixed: Some(mixed),
        ..carts.fields[0].clone()
    };
    *it.database.details.lock().unwrap() = vec![ObjectDetail {
        fields: vec![total],
        sampled_documents: Some(1_000),
        ..carts
    }];
    it.search("carts");
    it.wait_for_found(&["carts*"]);
    it.cx.simulate_keystrokes("alt-enter");
    it.wait_for_structures((&["carts"], 0));
    let mut heights = (50_u16..400).step_by(10).cycle();
    let click = |it: &mut Opened<'_>| {
        // Somewhere below the warning.
        let width = it.cx.update(|window, _| window.viewport_size().width);
        let button = point(width - px(250.), px(f32::from(heights.next().unwrap())));
        it.cx.simulate_click(button, Modifiers::none());
        let asked = it.database.rows.asked.lock().unwrap();
        asked.first().and_then(|asked| asked.filter.clone())
    };
    let texts = r#"total is ["string", "symbol"]"#.to_owned();
    it.wait_for(click, &Some(texts));
}

#[gpui::test]
fn past_scripts_and_saved_ones_open_on_their_connection(cx: &mut TestAppContext) {
    let (mut it, shop) = open_with_scripts(cx);
    it.record_run((shop, "db.users.find()"));
    let query = query_on(Some(shop));
    it.save_query(query.clone());
    it.search("users");
    it.wait_for_found(&["db.users.find()*"]);
    it.cx.simulate_keystrokes("enter");
    let run = ("db.users.find()".to_owned(), Some(shop));
    it.wait_for(Opened::consoles, &vec![run.clone()]);
    it.search("revenue");
    it.wait_for_found(&["Revenue by month*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for(Opened::consoles, &vec![run, (query.source, Some(shop))]);
    assert_eq!(it.database.sources(), [""; 0]);
}

impl Opened<'_> {
    /// Where the console of each tab starts a run, in order.
    fn databases(&mut self) -> Vec<Option<String>> {
        let layout = self.layout.borrow();
        layout.tabs.iter().map(|tab| tab.database.clone()).collect()
    }

    /// Opens what is found first for the words, in one more tab.
    fn open_found_for(&mut self, words: &str, found: &str) {
        let before = self.consoles().len();
        self.search(words);
        self.wait_for_found(&[found]);
        self.cx.simulate_keystrokes("enter");
        self.wait_for(|it| it.consoles().len(), &(before + 1));
    }
}

fn named(name: &str) -> Option<String> {
    Some(name.to_owned())
}

#[gpui::test]
fn past_scripts_and_saved_ones_open_on_their_database(cx: &mut TestAppContext) {
    let (mut it, shop) = open_with_scripts(cx);
    it.record_run_in(Some("archive"), (shop, "db.users.find()"));
    it.record_run((shop, "db.stock.find()"));
    let query = SavedQuery {
        database: named("activity"),
        ..query_on(Some(shop))
    };
    it.save_query(query);
    it.open_found_for("users", "db.users.find()*");
    it.open_found_for("stock", "db.stock.find()*");
    it.open_found_for("revenue", "Revenue by month*");
    assert_eq!(it.databases(), [named("archive"), None, named("activity")]);
}

#[gpui::test]
fn a_query_keeps_the_database_it_was_saved_on(cx: &mut TestAppContext) {
    let (mut it, _) = open_with_scripts(cx);
    it.search("carts");
    it.wait_for_found(&["carts*"]);
    it.cx.simulate_keystrokes("cmd-enter");
    it.cx.simulate_input("find carts");
    it.save_as("Carts");
    let saved = |it: &mut Opened<'_>| {
        let queries = SavedQueries::new(it.store.clone());
        let saved = it.runtime.block_on(queries.load()).unwrap();
        saved
            .into_iter()
            .map(|it| (it.source, it.database))
            .collect::<Vec<_>>()
    };
    it.wait_for(saved, &vec![("find carts".to_owned(), named("archive"))]);
    it.cx.simulate_input(" again");
    it.cx.simulate_keystrokes("cmd-s");
    let again = "find carts again".to_owned();
    it.wait_for(saved, &vec![(again, named("archive"))]);
}

#[gpui::test]
fn a_script_whose_database_is_gone_opens_on_the_default(cx: &mut TestAppContext) {
    let (mut it, shop) = open_with_scripts(cx);
    *it.database.catalog.lock().unwrap() = vec![CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Database,
            path: vec!["archive".to_owned()],
        },
        estimated_rows: None,
        size_bytes: None,
    }];
    it.record_run_in(Some("archive"), (shop, "find users"));
    it.record_run_in(Some("dropped"), (shop, "find stock"));
    it.open_found_for("users", "find users*");
    it.open_found_for("stock", "find stock*");
    // Nobody is asked to sign in just to look at a script.
    assert_eq!(*it.database.connects.lock().unwrap(), 0);
    it.open_session(shop);
    it.wait_for(Opened::databases, &vec![named("archive"), None]);
}

#[gpui::test]
fn a_run_stays_on_the_database_that_the_picker_showed(cx: &mut TestAppContext) {
    let (mut it, shop) = open_with_scripts(cx);
    it.record_run_in(Some("dropped"), (shop, "find stock"));
    it.open_found_for("stock", "find stock*");
    it.cx.simulate_keystrokes("cmd-enter");
    let asked = |it: &mut Opened<'_>| it.database.databases.lock().unwrap().clone();
    it.wait_for(asked, &vec![named("dropped")]);
    it.cx.run_until_parked();
    assert_eq!(it.databases(), [named("dropped")]);
}

#[gpui::test]
fn a_saved_query_can_go_to_a_connection_that_runs_scripts(cx: &mut TestAppContext) {
    let (mut it, _) = open_with_scripts(cx);
    it.save_query(query_on(None));
    it.search("revenue");
    it.wait_for_found(&["Revenue by month*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_found(&["activity*", "shop"]);
}

#[gpui::test]
fn names_are_fetched_again_after_a_script_that_can_change_them(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Development)]);
    let database = Arc::clone(&world.database);
    *database.names.lock().unwrap() = Some(names_of("carts"));
    let mut it = open_on(world, "", cx);
    it.cx.simulate_keystrokes("cmd-t");
    let mut run_and_find = |script: &str, found: &str| {
        it.cx.simulate_keystrokes("cmd-a");
        it.cx.simulate_input(script);
        it.cx.simulate_keystrokes("cmd-enter");
        it.search("status");
        it.wait_for_found(&[found]);
        it.cx.simulate_keystrokes("escape");
    };
    run_and_find("find carts", "carts.status*");
    *database.names.lock().unwrap() = Some(names_of("orders"));
    run_and_find("drop carts", "orders.status*");
    // The first document makes the collection.
    *database.names.lock().unwrap() = Some(names_of("returns"));
    run_and_find("update returns", "returns.status*");
}
