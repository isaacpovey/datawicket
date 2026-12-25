use std::sync::Arc;

use datawicket_core::{
    catalog::{Field, MixedTypes, ObjectDetail, ObjectKind, ObjectRef},
    connection::{ConnectionId, Environment},
};
use datawicket_store::{Catalog, Catalogs, SavedObject};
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
