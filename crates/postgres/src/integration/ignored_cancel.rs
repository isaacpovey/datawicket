//! RDS Proxy ignores requests to cancel.

use std::time::Duration;

use datawicket_core::{
    engine::{EngineError, Limits, RunEvent, RunRequest, Stop},
    value::Value,
};
use tokio::time::{sleep, timeout};

use super::{
    console::{Console, Outcome},
    on_each_version,
    relay::{Relay, Silent},
    server::Server,
};

on_each_version!(
    says_what_asked_for_the_stop,
    a_lost_connection_is_only_that,
    a_cancel_while_a_batch_arrives,
    a_batch_that_arrives_when_the_time_is_up,
    a_cancel_in_a_transaction_the_user_opened,
    a_cancel_that_leaves_the_users_transaction_open,
    only_a_change_that_is_gone_is_undone,
    a_block_that_commits_is_never_known_to_be_undone,
    a_rollback_without_an_answer,
    a_confirmed_cancel_and_a_rollback_without_an_answer,
);

/// Includes what the engine does before the statement itself.
const TIME_LIMIT: Duration = Duration::from_secs(5);
const SLEEP: &str = "select pg_sleep(60)";
const CONNECTION: &str = "select pg_backend_pid()";
const WIDE: &str = "select repeat('x', 100000) from generate_series(1, 1000)";
/// More than what waits for a reader, and less than a batch of wide rows.
const PART_OF_A_BATCH: usize = 24 * 1024 * 1024;
const TOO_LONG: EngineError = EngineError::StopUnconfirmed(Stop::TimedOut(TIME_LIMIT));
const CANCELLED: EngineError = EngineError::StopUnconfirmed(Stop::Cancelled);

impl Console {
    /// Nobody reads the rest, so the run is held up while it passes on rows.
    async fn cancel_while_rows_arrive(&self, source: &str) -> Outcome {
        let (mut handle, cancel) = self.start(source).await;
        while !matches!(handle.events.recv().await.unwrap(), RunEvent::Rows(_)) {}
        cancel.cancel();
        Outcome::of(handle).await
    }

    fn within_the_limit(&self, source: &str) -> RunRequest {
        let request = self.request(source);
        RunRequest {
            limits: Limits {
                time: TIME_LIMIT,
                ..request.limits
            },
            ..request
        }
    }

    async fn sees(&self, (condition, expected): (&str, i64)) {
        let count = format!("select count(*) from pg_stat_activity where {condition}");
        let reached = async {
            while self.value(&count).await != Value::Int64(expected) {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(30), reached).await.unwrap();
    }
}

async fn says_what_asked_for_the_stop(server: Server) {
    let relay = Relay::before((&server, Silent::Never)).await;
    let watcher = Console::open(&server).await;
    let console = relay.console(&server).await;
    let writable = console.other_tab();
    let read_only = console.other_tab();
    let tabs = [&console, &writable, &read_only];
    let mut before = vec![];
    for tab in tabs {
        before.push(tab.value(CONNECTION).await);
    }
    let read_only_request = RunRequest {
        read_only: true,
        ..read_only.within_the_limit(SLEEP)
    };
    let (handle, cancel) = console.start(SLEEP).await;
    let cancel_when_all_run = async {
        watcher.sees(("wait_event = 'PgSleep'", 3)).await;
        cancel.cancel();
        relay.was_asked_to_cancel(3).await;
    };
    let (cancelled, too_long, too_long_to_read, ()) = tokio::join!(
        Outcome::of(handle),
        writable.run_request(writable.within_the_limit(SLEEP)),
        read_only.run_request(read_only_request),
        cancel_when_all_run,
    );
    assert_eq!(cancelled.result, Err(CANCELLED));
    assert_eq!(too_long.result, Err(TOO_LONG));
    assert_eq!(too_long_to_read.result, Err(TOO_LONG));
    for (tab, before) in tabs.into_iter().zip(before) {
        assert_ne!(tab.value(CONNECTION).await, before);
    }
}

async fn a_lost_connection_is_only_that(server: Server) {
    let relay = Relay::before((&server, Silent::Never)).await;
    let watcher = Console::open(&server).await;
    let console = relay.console(&server).await;
    let before = console.value(CONNECTION).await;
    let (running, _) = console.start(SLEEP).await;
    let (stopping, cancel) = console.other_tab().start(SLEEP).await;
    watcher.sees(("wait_event = 'PgSleep'", 2)).await;
    cancel.cancel();
    relay.was_asked_to_cancel(1).await;
    relay.cut();
    for handle in [running, stopping] {
        assert_eq!(Outcome::of(handle).await.result, Err(EngineError::Lost));
    }
    assert_ne!(console.value(CONNECTION).await, before);
}

async fn a_cancel_while_a_batch_arrives(server: Server) {
    let relay = Relay::before((&server, Silent::AfterBytes(PART_OF_A_BATCH))).await;
    let console = relay.console(&server).await;
    let outcome = console.cancel_while_rows_arrive(WIDE).await;
    assert_eq!(outcome.result, Err(CANCELLED));
}

async fn a_batch_that_arrives_when_the_time_is_up(server: Server) {
    let relay = Relay::before((&server, Silent::AfterBytes(PART_OF_A_BATCH))).await;
    let holder = Console::open(&server).await;
    holder.setup("select pg_advisory_lock(7)").await;
    let console = relay.console(&server).await;
    let source = "select repeat('x', 100000), case i when 1 then pg_advisory_xact_lock(7)::text end
        from generate_series(1, 1000) i";
    let rows_when_too_late = async {
        relay.was_asked_to_cancel(1).await;
        holder.setup("select pg_advisory_unlock(7)").await;
    };
    let (outcome, ()) = tokio::join!(
        console.run_request(console.within_the_limit(source)),
        rows_when_too_late,
    );
    assert_eq!(outcome.result, Err(TOO_LONG));
}

async fn a_cancel_in_a_transaction_the_user_opened(server: Server) {
    let relay = Relay::before((&server, Silent::AfterBytes(PART_OF_A_BATCH))).await;
    let console = relay.console(&server).await;
    let before = console.value(CONNECTION).await;
    console.setup("begin").await;
    let outcome = console.cancel_while_rows_arrive(WIDE).await;
    assert_eq!(outcome.result, Err(CANCELLED));
    assert_ne!(console.value(CONNECTION).await, before);
}

async fn a_cancel_that_leaves_the_users_transaction_open(server: Server) {
    let console = Console::open(&server).await;
    console.setup("begin; set local shop.mark = 'here'").await;
    let outcome = console.cancel_while_rows_arrive(WIDE).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    let mark = console.value("select current_setting('shop.mark')").await;
    assert_eq!(mark, Value::Text("here".to_owned()));
}

/// The rows come back once all of them are changed.
async fn only_a_change_that_is_gone_is_undone(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table wide as select 1 as price from generate_series(1, 1000)")
        .await;
    let update = "update wide set price = price + 1 returning repeat('x', 100000)";
    let price = "select max(price) from wide";

    let outcome = console.cancel_while_rows_arrive(update).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    assert_eq!((outcome.affected, outcome.undone), (vec![], vec![0]));
    assert_eq!(console.value(price).await, Value::Int32(1));

    console.setup("begin").await;
    let outcome = console.cancel_while_rows_arrive(update).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    assert_eq!((outcome.affected, outcome.undone), (vec![], vec![]));
    assert_eq!(console.value(price).await, Value::Int32(2));

    // The server itself stops this one, which ends the transaction too
    console.setup("rollback").await;
    let holder = console.other_tab();
    holder.setup("begin; lock table wide").await;
    console.setup("begin").await;
    let (handle, cancel) = console.start("update wide set price = 9").await;
    holder.sees(("wait_event_type = 'Lock'", 1)).await;
    cancel.cancel();
    let outcome = Outcome::of(handle).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    assert_eq!((outcome.affected, outcome.undone), (vec![], vec![0]));
}

async fn a_block_that_commits_is_never_known_to_be_undone(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int)").await;
    let block = "do $$ begin insert into orders values (1); commit; perform pg_sleep(60); end $$";
    let (handle, cancel) = console.start(block).await;
    let watcher = console.other_tab();
    watcher.sees(("wait_event = 'PgSleep'", 1)).await;
    cancel.cancel();
    let outcome = Outcome::of(handle).await;
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    assert_eq!(outcome.undone, Vec::<usize>::new());
    let kept = console.value("select count(*) from orders").await;
    assert_eq!(kept, Value::Int64(1));
}

async fn a_rollback_without_an_answer(server: Server) {
    let relay = Relay::before((&server, Silent::AtRollback)).await;
    let console = relay.console(&server).await;
    let request = RunRequest {
        read_only: true,
        ..console.request("select 1 / 0")
    };
    let outcome = console.run_request(request).await;
    assert_eq!(outcome.result, Err(EngineError::Lost));
}

async fn a_confirmed_cancel_and_a_rollback_without_an_answer(server: Server) {
    let relay = Relay::before((&server, Silent::AtRollback)).await;
    let watcher = Console::open(&server).await;
    let console = relay.console(&server).await;
    let before = console.value(CONNECTION).await;
    let (handle, cancel) = console.start(SLEEP).await;
    watcher.sees(("wait_event = 'PgSleep'", 1)).await;
    cancel.cancel();
    assert_eq!(
        Outcome::of(handle).await.result,
        Err(EngineError::Cancelled)
    );
    assert_ne!(console.value(CONNECTION).await, before);
}
