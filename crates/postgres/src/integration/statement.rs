use std::{
    num::NonZeroU64,
    time::{Duration, Instant},
};

use datawicket_core::{
    engine::{EngineError, Limits, RunRequest},
    value::Value,
};

use super::{
    console::{Console, Outcome},
    on_each_version,
    server::Server,
};

on_each_version!(
    cancel,
    cancel_nobody_reads,
    reader_gone,
    close_tab,
    close_tab_nobody_reads,
    time_limit,
    time_limit_covers_every_batch,
    a_slow_reader_uses_no_time,
    an_administrator_cancels,
    error_position,
    lost_connection,
    undecodable_text,
);

const A_MOMENT: Duration = Duration::from_millis(300);
const A_SECOND: Duration = Duration::from_secs(1);
const A_MINUTE: Duration = Duration::from_secs(60);
const SLEEPERS: &str = "select count(*) from pg_stat_activity where wait_event = 'PgSleep'";
const CONNECTIONS: &str =
    "select count(*) from pg_stat_activity where backend_type = 'client backend'";

impl Console {
    fn request_within(&self, source: &str, time: Duration) -> RunRequest {
        let request = self.request(source);
        RunRequest {
            limits: Limits {
                rows: NonZeroU64::new(1_000_000).unwrap(),
                time,
                ..request.limits
            },
            ..request
        }
    }
}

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

async fn cancel_nobody_reads(server: Server) {
    let console = Console::open(&server).await;
    console.setup("set application_name = 'kept'").await;
    let connection = "select pg_backend_pid() || current_setting('application_name')";
    let before = console.value(connection).await;
    for source in [
        "select repeat('x', 100000) from generate_series(1, 2000)",
        // The server stores a batch before it sends any of it, so none of these rows arrive.
        "select repeat('x', 100000), pg_sleep(case id when 500 then 60 else 0 end) \
         from generate_series(1, 500) id",
    ] {
        let request = console.request_within(source, A_MINUTE);
        let cancel = request.cancel.clone();
        let handle = console.session.run(request).await.unwrap();
        tokio::time::sleep(2 * A_SECOND).await;

        let asked = Instant::now();
        cancel.cancel();
        let outcome = Outcome::of(handle).await;

        assert!(asked.elapsed() < 5 * A_SECOND);
        assert_eq!(outcome.result, Err(EngineError::Cancelled));
        assert_eq!(console.value(connection).await, before);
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

async fn close_tab_nobody_reads(server: Server) {
    let console = Console::open(&server).await;
    let request = console.request_within("select generate_series(1, 100000)", A_MINUTE);
    let handle = console.session.run(request).await.unwrap();
    tokio::time::sleep(A_SECOND).await;
    console.session.close_tab(console.tab).await;
    assert_eq!(
        Outcome::of(handle).await.result,
        Err(EngineError::Cancelled)
    );
}

async fn time_limit(server: Server) {
    let console = Console::open(&server).await;
    let request = console.request_within("select pg_sleep(60)", A_MOMENT);
    let outcome = console.run_request(request).await;
    assert_eq!(outcome.result, Err(EngineError::TimedOut(A_MOMENT)));
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}

async fn time_limit_covers_every_batch(server: Server) {
    let console = Console::open(&server).await;
    // Each batch of 500 takes about 0.6 s.
    let source = "select pg_sleep(0.001) from generate_series(1, 5000)";
    let outcome = console
        .run_request(console.request_within(source, 2 * A_SECOND))
        .await;
    assert_eq!(outcome.result, Err(EngineError::TimedOut(2 * A_SECOND)));
    assert_eq!(console.value(SLEEPERS).await, Value::Int64(0));
}

async fn a_slow_reader_uses_no_time(server: Server) {
    let console = Console::open(&server).await;
    // Wide enough for the server to be stuck in the middle of sending a batch.
    let source = "select repeat('x', 100000) from generate_series(1, 2000)";
    let request = console.request_within(source, 4 * A_SECOND);
    let handle = console.session.run(request).await.unwrap();
    tokio::time::sleep(5 * A_SECOND).await;
    let summary = Outcome::of(handle).await.result.unwrap();
    assert_eq!(summary.returned, 2_000);
}

/// The same SQLSTATE as our own cancel, after a read that took longer than the limit.
async fn an_administrator_cancels(server: Server) {
    let console = Console::open(&server).await;
    let source = "select pg_sleep(case id when 50000 then 60 else 0 end) \
         from generate_series(1, 50000) id";
    let request = console.request_within(source, 3 * A_SECOND);
    let handle = console.session.run(request).await.unwrap();
    tokio::time::sleep(4 * A_SECOND).await;
    let reading = tokio::spawn(Outcome::of(handle));
    let administrator = console.other_tab();
    while administrator.value(SLEEPERS).await == Value::Int64(0) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    administrator
        .setup("select pg_cancel_backend(pid) from pg_stat_activity where wait_event = 'PgSleep'")
        .await;
    assert_eq!(reading.await.unwrap().code(), "57014");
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

/// Nothing here can read LATIN1, so the connection is replaced.
async fn undecodable_text(server: Server) {
    let console = Console::open(&server).await;
    console.setup("set client_encoding = 'LATIN1'").await;
    let outcome = console.run("select chr(233)").await;
    assert!(matches!(outcome.result, Err(EngineError::Driver(_))));
    assert_eq!(
        console.value("select chr(233)").await,
        Value::Text("é".to_owned())
    );
}
