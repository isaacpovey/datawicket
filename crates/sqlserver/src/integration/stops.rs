use std::time::Duration;

use datawicket_core::{browse::CountRequest, engine::EngineError, value::Value};
use tokio::time::{Instant, sleep, timeout};

use super::{
    console::{Console, Outcome, table},
    on_each_version,
    server::Server,
};

on_each_version!(
    cancel,
    cancel_while_rows_arrive,
    the_time_limit,
    cancel_while_waiting_for_a_lock,
    a_dropped_count_stops_on_the_server,
    closing_a_tab_stops_its_run,
    a_killed_connection,
);

const SLOW: &str = "waitfor delay '0:01:00'";
const ENDLESS: &str =
    "select a.* from sys.all_columns a cross join sys.all_columns b cross join sys.all_columns c";
const SOON: Duration = Duration::from_secs(10);

/// How many statements of the test run right now, besides this one.
async fn at_work(admin: &Console) -> Value {
    admin
        .value(
            "select count(*) from sys.dm_exec_requests r
             join sys.dm_exec_sessions s on s.session_id = r.session_id
             where s.is_user_process = 1 and r.database_id = db_id() and r.session_id <> @@spid",
        )
        .await
}

async fn until_at_work((admin, count): (&Console, i32)) {
    let reached = async {
        while at_work(admin).await != Value::Int32(count) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(20), reached).await.unwrap();
}

async fn cancel(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    let request = console.request(&format!("begin tran; {SLOW}"));
    let cancel = request.cancel.clone();
    let handle = console.session.run(request).await.unwrap();
    until_at_work((&admin, 1)).await;
    cancel.cancel();
    let outcome = timeout(SOON, Outcome::of(handle)).await.unwrap();
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    until_at_work((&admin, 0)).await;
    // The tab keeps its connection and its transaction.
    let next = console.run("select @@trancount").await;
    assert_eq!(
        (next.on, next.rows),
        (outcome.on, vec![vec![Value::Int32(1)]])
    );
}

async fn cancel_while_rows_arrive(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    let mut request = console.request(ENDLESS);
    request.limits.rows = std::num::NonZeroU64::MAX;
    let cancel = request.cancel.clone();
    let handle = console.session.run(request).await.unwrap();
    // Nobody reads, so the run waits for the reader.
    sleep(Duration::from_millis(500)).await;
    cancel.cancel();
    let outcome = timeout(SOON, Outcome::of(handle)).await.unwrap();
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    until_at_work((&admin, 0)).await;
    assert_eq!(console.run("select 1").await.on, outcome.on);
}

async fn the_time_limit(server: Server) {
    let console = Console::open(&server).await;
    let limit = Duration::from_millis(500);
    for source in [SLOW, "select 1; waitfor delay '0:01:00'; select 2"] {
        let mut request = console.request(source);
        request.limits.time = limit;
        let started = Instant::now();
        let outcome = console.run_request(request).await;
        assert_eq!(outcome.result, Err(EngineError::TimedOut(limit)));
        assert!(started.elapsed() < SOON);
    }
}

async fn cancel_while_waiting_for_a_lock(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    let theirs = console.other_tab();
    theirs.setup("create table orders (id int); insert orders values (1); begin tran; update orders set id = 2").await;
    let request = console.request("update orders set id = 3 where id = 1");
    let cancel = request.cancel.clone();
    let handle = console.session.run(request).await.unwrap();
    until_at_work((&admin, 1)).await;
    cancel.cancel();
    let outcome = timeout(SOON, Outcome::of(handle)).await.unwrap();
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    until_at_work((&admin, 0)).await;
}

/// Also when it does nothing but wait for a lock.
async fn a_dropped_count_stops_on_the_server(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    console
        .setup("create table orders (id int); insert orders values (1);\ngo\ncreate view many as select a.object_id from sys.all_columns a cross join sys.all_columns b cross join sys.all_columns c")
        .await;
    let many = datawicket_core::catalog::ObjectRef {
        kind: datawicket_core::catalog::ObjectKind::View,
        ..table(&server, "many")
    };
    console.setup("begin tran; update orders set id = 2").await;
    for object in [many, table(&server, "orders")] {
        let request = CountRequest {
            object,
            filter: None,
        };
        let count = console.session.count(&request);
        let started = async {
            until_at_work((&admin, 1)).await;
        };
        tokio::select! {
            counted = count => panic!("{counted:?}"),
            () = started => {}
        }
        until_at_work((&admin, 0)).await;
    }
    console.setup("rollback").await;
    let request = CountRequest {
        object: table(&server, "orders"),
        filter: None,
    };
    assert_eq!(console.session.count(&request).await, Ok(1));
}

async fn closing_a_tab_stops_its_run(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    let handle = console.session.run(console.request(SLOW)).await.unwrap();
    until_at_work((&admin, 1)).await;
    timeout(SOON, console.session.close_tab(console.tab))
        .await
        .unwrap();
    assert_eq!(
        Outcome::of(handle).await.result,
        Err(EngineError::Cancelled)
    );
    until_at_work((&admin, 0)).await;
}

async fn a_killed_connection(server: Server) {
    let (console, admin) = (Console::open(&server).await, Console::admin(&server).await);
    let Value::Int32(id) = console.value("select cast(@@spid as int)").await else {
        panic!("a number");
    };
    let handle = console.session.run(console.request(SLOW)).await.unwrap();
    until_at_work((&admin, 1)).await;
    admin.setup(&format!("kill {id}")).await;
    let outcome = timeout(SOON, Outcome::of(handle)).await.unwrap();
    assert_eq!(outcome.result, Err(EngineError::Lost));
    let mut request = console.request("select 1");
    request.on = outcome.on;
    assert_eq!(
        console.run_request(request).await.result,
        Err(EngineError::Reconnected)
    );
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}
