use std::sync::Arc;

use datawicket_access::Reason;
use datawicket_core::engine::{Engine, Limits};
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{AgentRequest, DenyReason, Outcome};
use tokio::runtime::Runtime;

use super::*;
use crate::test_world::{FakeDatabase, wait_until, with_postgres::Server};

const ENDLESS: &str = "select count(*) from generate_series(1, 100000000000) id";
const RUNNING: &str = "select state from pg_stat_activity \
    where state = 'active' and query like 'fetch %' and pid <> pg_backend_pid()";

fn unticking_a_connection_stops_what_runs_on_it(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    let running = || runtime.block_on(server.texts(RUNNING)).len();
    let engine: Arc<dyn Engine> = Arc::new(PostgresEngine::default());
    let world = World::with_engine(
        vec![server.connection()],
        (Arc::new(FakeDatabase::default()), engine),
    );
    let connection = world.connections[0].id;
    let agent = world.save_agent("helper", &[connection]);
    let (_, _, cx) = open_page(&world, cx);
    let client = world.broker.client(signed("helper"));
    let request = AgentRequest {
        connection,
        source: ENDLESS.to_owned(),
        reason: "to count".to_owned(),
        limits: Limits {
            rows: 10.try_into().unwrap(),
            bytes: None,
            time: Duration::from_secs(600),
        },
        answer_by: soon_enough(),
    };
    let bridge = world.bridge();
    let query = bridge.run(async move { client.submit(request).await });
    wait_until(cx, |_| running() > 0);

    cx.simulate_keystrokes("tab space");
    wait_until(cx, |_| running() == 0);
    assert!(world.sees(agent).is_empty());
    let outcome = world.block_on(query).unwrap().unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Denied {
                reason: DenyReason::Rule(Reason::ConnectionHidden),
                ..
            }
        ),
        "{outcome:?}"
    );
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn unticking_a_connection_stops_what_runs_on_it_on_postgres_14(cx: &mut TestAppContext) {
    unticking_a_connection_stops_what_runs_on_it("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn unticking_a_connection_stops_what_runs_on_it_on_postgres_18(cx: &mut TestAppContext) {
    unticking_a_connection_stops_what_runs_on_it("18", cx);
}
