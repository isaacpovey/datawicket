//! What a change that fails midway leaves behind comes from the real server here.

use std::{num::NonZeroU32, sync::Arc};

use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    catalog::{ObjectKind, ObjectRef},
    engine::Session,
};
use datawicket_mongo::MongoEngine;
use tokio::runtime::Runtime;

use super::*;
use crate::{
    console::problem::Problem,
    test_world::{
        FakeDatabase,
        with_mongo::{Server, session},
    },
};

const CARTS: &str =
    "db.getSiblingDB('activity').carts.insertMany([{ _id: 1, total: 1 }, { _id: 2, total: 'x' }])";
/// The second cart has no number to add to. The filter gives somebody time to press Run.
const ADD_ONE: &str = "db.getSiblingDB('activity').carts.updateMany(
    { $where: 'sleep(300) || true' }, { $inc: { total: 1 } })";

/// Those that have the first cart as it was at first.
async fn untouched(session: &dyn Session) -> usize {
    let request = BrowseRequest {
        object: ObjectRef {
            kind: ObjectKind::Collection,
            path: vec!["activity".to_owned(), "carts".to_owned()],
        },
        filter: Some("{ _id: 1, total: 1 }".to_owned()),
        sort: None,
        after: None,
        limit: NonZeroU32::MIN,
    };
    let PageContent::Documents(found) = session.browse(&request).await.unwrap().content else {
        panic!("it has documents");
    };
    found.len()
}

fn nothing_follows_a_change_that_failed_midway(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::launch(version));
    let engine = Arc::new(MongoEngine::default());
    let fake = Arc::new(FakeDatabase::default());
    let world = World::with_engine(vec![server.connection()], (fake, engine));
    let elsewhere = session(&world);
    let mut open = open_writable(&world, CARTS, cx);
    open.run_all();
    open.wait_for_end();
    assert_eq!(world.block_on(untouched(elsewhere.as_ref())), 1);

    // On a slow machine it can be over before anybody presses Run.
    let was_in_time = (0..20).any(|_| {
        open.write(ADD_ONE);
        open.run_all();
        open.wait_until_it_started();
        open.write("1 + 1");
        open.look_away_until_it_ended();
        open.is_working()
    });
    assert!(was_in_time, "it was always over before Run was pressed");
    open.run_all();
    open.wait_for_end();
    assert_eq!(world.block_on(untouched(elsewhere.as_ref())), 0);
    let refused = open.console.read_with(open.cx, |console, _| {
        let shown = console.shown.as_ref().unwrap();
        let ending = shown.results.ending.clone().unwrap();
        assert!(matches!(ending, Ending::Failed(_)));
        Some(Problem::next_did_not_start(&ending))
    });
    let said = |open: &mut Open<'_>| {
        open.console
            .read_with(open.cx, |console, _| console.problem.clone())
    };
    assert_eq!(said(&mut open), refused);

    open.run_all();
    open.wait_for_end();
    assert_eq!(
        said(&mut open),
        refused,
        "a sum sends nothing to the server"
    );
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn nothing_follows_a_change_that_failed_midway_on_mongo_6(cx: &mut TestAppContext) {
    nothing_follows_a_change_that_failed_midway("6", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn nothing_follows_a_change_that_failed_midway_on_mongo_8(cx: &mut TestAppContext) {
    nothing_follows_a_change_that_failed_midway("8", cx);
}
