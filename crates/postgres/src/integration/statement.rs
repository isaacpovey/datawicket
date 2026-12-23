use std::time::{Duration, Instant};

use datawicket_core::{
    engine::{EngineError, Limits, RunEvent, RunRequest},
    value::Value,
};

use super::{
    console::{Console, Outcome},
    on_each_version,
    server::Server,
};

on_each_version!(
    cancel,
    reader_gone,
    close_tab,
    time_limit,
    notices,
    error_position,
    lost_connection,
);

const A_MOMENT: Duration = Duration::from_millis(300);
const SLEEPERS: &str = "select count(*) from pg_stat_activity where wait_event = 'PgSleep'";
const CONNECTIONS: &str =
    "select count(*) from pg_stat_activity where backend_type = 'client backend'";

async fn cancel(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create temp table cart (id int)").await;
    for sleep in [
        "select pg_sleep(60)",
        "do $$ begin perform pg_sleep(60); end $$",
    ] {
        let request = console.request(sleep);
        let cancel = request.cancel.clone();
        let handle = console.session.run(request).await.unwrap();
        tokio::time::sleep(A_MOMENT).await;
        assert_eq!(console.other_tab().value(SLEEPERS).await, Value::Int64(1));

        let asked = Instant::now();
        cancel.cancel();
        let outcome = Outcome::of(handle).await;

        assert!(asked.elapsed() < Duration::from_secs(1));
        assert_eq!(outcome.result, Err(EngineError::Cancelled));
        assert_eq!(console.other_tab().value(SLEEPERS).await, Value::Int64(0));
        // The same server connection still has the temporary table.
        assert_eq!(
            console.value("select count(*) from cart").await,
            Value::Int64(0)
        );
    }
}

async fn reader_gone(server: Server) {
    let console = Console::open(&server).await;
    let handle = console
        .session
        .run(console.request("select pg_sleep(60)"))
        .await
        .unwrap();
    tokio::time::sleep(A_MOMENT).await;
    drop(handle);
    let asked = Instant::now();
    assert_eq!(console.value("select 1").await, Value::Int32(1));
    assert!(asked.elapsed() < Duration::from_secs(1));
}

async fn close_tab(server: Server) {
    let console = Console::open(&server).await;
    let other = console.other_tab();
    let handle = console
        .session
        .run(console.request("select pg_sleep(60)"))
        .await
        .unwrap();
    tokio::time::sleep(A_MOMENT).await;
    assert_eq!(other.value(CONNECTIONS).await, Value::Int64(3));

    let asked = Instant::now();
    console.session.close_tab(console.tab).await;

    assert!(asked.elapsed() < Duration::from_secs(1));
    assert_eq!(
        Outcome::of(handle).await.result,
        Err(EngineError::Cancelled)
    );
    tokio::time::sleep(A_MOMENT).await;
    assert_eq!(other.value(CONNECTIONS).await, Value::Int64(2));
}

async fn time_limit(server: Server) {
    let console = Console::open(&server).await;
    let request = console.request("select pg_sleep(60)");
    let request = RunRequest {
        limits: Limits {
            time: A_MOMENT,
            ..request.limits
        },
        ..request
    };
    let outcome = console.run_request(request).await;
    assert_eq!(outcome.result, Err(EngineError::TimedOut(A_MOMENT)));
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}

async fn notices(server: Server) {
    let console = Console::open(&server).await;
    let request = console.request("do $$ begin raise notice 'packed % orders', 3; end $$");
    let mut handle = console.session.run(request).await.unwrap();
    let mut notices = vec![];
    while let Some(event) = handle.events.recv().await {
        if let RunEvent::Notice(notice) = event {
            notices.push(notice);
        }
    }
    assert_eq!(notices, ["packed 3 orders"]);
}

async fn error_position(server: Server) {
    let console = Console::open(&server).await;
    for source in [
        "select 'é 日本 🦀', missing",
        "select 'é'; select '日本', missing",
        "select 'é'; select '🦀' where missing = 1",
    ] {
        let Err(EngineError::Query { code, position, .. }) = console.run(source).await.result
        else {
            panic!("{source} must fail on the server");
        };
        assert_eq!(code.as_deref(), Some("42703"));
        assert_eq!(position, source.find("missing"));
    }
    let Err(EngineError::Query { position, .. }) = console.run("select 1 / 0").await.result else {
        panic!("dividing by zero must fail on the server");
    };
    assert_eq!(position, None);
}

async fn lost_connection(server: Server) {
    let console = Console::open(&server).await;
    let outcome = console
        .run("select pg_terminate_backend(pg_backend_pid())")
        .await;
    assert_eq!(outcome.result, Err(EngineError::Lost));
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}
