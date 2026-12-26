//! Runs that wait for another one in their tab.

use std::time::Duration;

use datawicket_core::{
    engine::{EngineError, RunHandle, RunRequest},
    value::Value,
};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::{
    console::{Admits, Console, Outcome},
    on_each_version,
    server::Server,
};

on_each_version!(cancelled_before_its_turn, tab_closed_before_its_turn);

/// More than the server can send before somebody reads it.
pub const NEVER_ENDS_UNREAD: &str = "select repeat('x', 100000) from generate_series(1, 1000)";

/// What waits for the front run would take for ever.
pub async fn soon<T>(work: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(20), work)
        .await
        .expect("it must not wait for the run in front")
}

impl Console {
    pub async fn start(&self, source: &str) -> (RunHandle, CancellationToken) {
        let request = self.request(source);
        let cancel = request.cancel.clone();
        (soon(self.session.run(request)).await.unwrap(), cancel)
    }
}

async fn cancelled_before_its_turn(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (place serial, name text)")
        .await;
    let (front, _) = console.start(NEVER_ENDS_UNREAD).await;
    let gate = Admits::first(0);
    let request = RunRequest {
        gate: gate.clone(),
        ..console.request("insert into orders (name) values ('cancelled')")
    };
    let cancel = request.cancel.clone();
    let cancelled = console.session.run(request).await.unwrap();
    cancel.cancel();
    let outcome = soon(Outcome::of(cancelled)).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));

    let (first, _) = console
        .start("insert into orders (name) values ('first')")
        .await;
    let (left, _) = console
        .start("insert into orders (name) values ('left')")
        .await;
    drop(left);
    let (last, cancel_last) = console.start("select 1").await;
    let (second, _) = console
        .start("insert into orders (name) values ('second')")
        .await;
    cancel_last.cancel();
    let outcome = soon(Outcome::of(last)).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));

    assert_eq!(Outcome::of(front).await.result.unwrap().returned, 1_000);
    Outcome::of(first).await.result.unwrap();
    Outcome::of(second).await.result.unwrap();
    assert!(gate.asked().is_empty());
    assert_eq!(
        console
            .value("select string_agg(name, ', ' order by place) from orders")
            .await,
        Value::Text("first, second".to_owned())
    );
}

async fn tab_closed_before_its_turn(server: Server) {
    let console = Console::open(&server).await;
    let (front, _) = console.start(NEVER_ENDS_UNREAD).await;
    let gate = Admits::first(0);
    let request = RunRequest {
        gate: gate.clone(),
        ..console.request("select 1")
    };
    let waiting = console.session.run(request).await.unwrap();
    soon(console.session.close_tab(console.tab)).await;
    for handle in [front, waiting] {
        let outcome = soon(Outcome::of(handle)).await;
        assert_eq!(outcome.result, Err(EngineError::Cancelled));
    }
    assert!(gate.asked().is_empty());
}
