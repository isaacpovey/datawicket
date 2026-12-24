//! What waits for what, and how many connections that takes.

use std::{future::Future, num::NonZeroU32, pin::pin, time::Duration};

use datawicket_core::{
    browse::{BrowseRequest, CountRequest},
    connection::TabId,
    engine::{EngineError, Matched::Unknown},
};
use tokio::{
    task::JoinSet,
    time::{Instant, sleep, timeout},
};
use tokio_postgres::Client;

use super::shop::{NAP, Shop, client, table};
use crate::{
    connection::CONNECT_TIMEOUT,
    integration::{
        console::Console,
        edits::{ORDERS, close},
        on_each_version,
        server::{Server, USER},
    },
};

on_each_version!(
    labels_wait_for_nothing,
    nothing_waits_for_a_count,
    waiting_for_a_turn_counts_too,
    an_edit_does_not_wait_for_a_page,
    waiting_counts_for_a_preview,
    connections_open_when_needed,
    never_more_than_five_connections,
    the_next_connection_waits_for_the_stopped_one,
    a_lookup_nobody_waits_for_ends,
);

const SOON: Duration = Duration::from_secs(5);
const PREVIEW_LIMIT: Duration = Duration::from_secs(3);
const TO_WAKE_UP: Duration = Duration::from_millis(500);
const LOCK: &str = "begin; lock table orders in access exclusive mode";
const CLOSE_ALL: &str = "update orders set status = 'closed' where id > 0";

fn page(filter: &str) -> BrowseRequest {
    BrowseRequest {
        object: table("public", "orders"),
        filter: Some(filter.to_owned()),
        sort: None,
        after: None,
        limit: NonZeroU32::MIN,
    }
}

fn counting(filter: &str) -> CountRequest {
    CountRequest {
        object: table("public", "orders"),
        filter: Some(filter.to_owned()),
    }
}

async fn count(admin: &Client, condition: &str) -> i64 {
    // Inside a transaction, the server would show the same state again.
    let look_again = "select pg_stat_clear_snapshot()";
    admin.batch_execute(look_again).await.unwrap();
    let count = format!(
        "select count(*) from pg_stat_activity
            where application_name = 'DataWicket tests' and {condition}"
    );
    admin.query_one(&count, &[]).await.unwrap().get(0)
}

async fn until(admin: &Client, (condition, expected): (&str, i64)) {
    let reached = async {
        while count(admin, condition).await != expected {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(SOON, reached).await.unwrap();
}

/// The session of a shop with orders, as a console that opens no tab by itself.
async fn with_orders(server: Server) -> (Shop, Console) {
    let shop = Shop::empty(server).await;
    shop.admin.batch_execute(ORDERS).await.unwrap();
    shop.admin.batch_execute(NAP).await.unwrap();
    let console = Console {
        session: shop.session.clone(),
        tab: TabId::generate(),
    };
    (shop, console)
}

async fn labels_wait_for_nothing(server: Server) {
    let (shop, console) = with_orders(server).await;
    let preview = console.operation(CLOSE_ALL).await;
    shop.admin.batch_execute(LOCK).await.unwrap();
    let mut blocked = JoinSet::new();
    let ours = console.clone();
    blocked.spawn(async move { drop(ours.session.browse(&page("true")).await) });
    let ours = console.clone();
    blocked.spawn(async move { drop(ours.session.describe(&table("public", "orders")).await) });
    let ours = console.clone();
    let edit = blocked.spawn(async move { drop(ours.save(vec![close(1)]).await) });
    until(&shop.admin, ("wait_event_type = 'Lock'", 3)).await;
    let label = || timeout(SOON, console.operation("select * from missing"));
    label().await.unwrap();

    edit.abort();
    until(&shop.admin, ("wait_event_type = 'Lock'", 2)).await;
    let ours = console.clone();
    let preview = blocked.spawn(async move { drop(ours.preview_of(preview).await) });
    until(&shop.admin, ("wait_event_type = 'Lock'", 3)).await;
    label().await.unwrap();
    assert!(!preview.is_finished());
}

async fn nothing_waits_for_a_count(server: Server) {
    let (shop, console) = with_orders(server).await;
    let ours = console.clone();
    let slow = tokio::spawn(async move { ours.session.count(&counting("nap(600)")).await });
    until(&shop.admin, ("wait_event = 'PgSleep'", 1)).await;
    let others = async {
        console.session.browse(&page("true")).await.unwrap();
        console.session.catalog().await.unwrap();
        assert_eq!(console.save(vec![close(1)]).await, Ok(()));
    };
    timeout(SOON, others).await.unwrap();
    assert!(!slow.is_finished());

    // Nobody waits for the first one any more
    slow.abort();
    until(&shop.admin, ("wait_event = 'PgSleep'", 0)).await;
    let counted = timeout(SOON, console.session.count(&counting("true"))).await;
    assert_eq!(counted.unwrap(), Ok(3));
}

async fn waiting_for_a_turn_counts_too(server: Server) {
    let (_shop, console) = with_orders(server).await;
    let asked = Instant::now();
    let mut slow = JoinSet::new();
    for _ in 0..2 {
        let ours = console.clone();
        slow.spawn(async move { ours.session.count(&counting("nap(600)")).await.map(drop) });
        let ours = console.clone();
        slow.spawn(async move { ours.session.browse(&page("nap(600)")).await.map(drop) });
    }
    for stopped in slow.join_all().await {
        assert!(matches!(stopped, Err(EngineError::TimedOut(_))));
    }
    assert!(asked.elapsed() < Duration::from_secs(40));
    // The turn comes when the connection of the stopped one is gone.
    let after_stopping = CONNECT_TIMEOUT + SOON;
    let counted = timeout(after_stopping, console.session.count(&counting("true"))).await;
    assert_eq!(counted.unwrap(), Ok(3));
}

async fn an_edit_does_not_wait_for_a_page(server: Server) {
    let (shop, console) = with_orders(server).await;
    let ours = console.clone();
    let slow = tokio::spawn(async move { ours.session.browse(&page("nap(600)")).await });
    until(&shop.admin, ("wait_event = 'PgSleep'", 1)).await;
    let saved = timeout(SOON, console.save(vec![close(1)])).await;
    assert_eq!(saved.unwrap(), Ok(()));
    slow.abort();
}

/// The preview waits for an edit that waits for someone else.
async fn waiting_counts_for_a_preview(server: Server) {
    let (shop, console) = with_orders(server).await;
    let operation = console.operation(CLOSE_ALL).await;
    let change = "begin; update orders set total = 0 where id = 1";
    shop.admin.batch_execute(change).await.unwrap();
    let ours = console.clone();
    let edit = tokio::spawn(async move { ours.save(vec![close(1)]).await });
    until(&shop.admin, ("wait_event_type = 'Lock'", 1)).await;

    let asked = Instant::now();
    let preview = console.preview_of(operation.clone()).await.unwrap();
    assert!(asked.elapsed() < PREVIEW_LIMIT + TO_WAKE_UP);
    assert_eq!(preview.matched, Unknown);

    shop.admin.batch_execute("commit").await.unwrap();
    assert_eq!(timeout(SOON, edit).await.unwrap().unwrap(), Ok(()));
    let preview = console.preview_of(operation).await.unwrap();
    assert_ne!(preview.matched, Unknown);
}

async fn connections_open_when_needed(server: Server) {
    let (shop, console) = with_orders(server).await;
    let open = async |expected| assert_eq!(count(&shop.admin, "true").await, expected);
    open(1).await;
    let operation = console.operation(CLOSE_ALL).await;
    console.session.server().await.unwrap();
    open(1).await;
    for _ in 0..2 {
        console.session.catalog().await.unwrap();
    }
    open(2).await;
    for _ in 0..2 {
        console.session.browse(&page("true")).await.unwrap();
    }
    open(3).await;
    console.preview_of(operation).await.unwrap();
    open(4).await;
    console.save(vec![close(1)]).await.unwrap();
    console.session.catalog().await.unwrap();
    open(4).await;
    for _ in 0..2 {
        console.session.count(&counting("true")).await.unwrap();
    }
    open(5).await;
}

/// Calls are dropped while they wait for the lock, and new ones start at once.
async fn never_more_than_five_connections(server: Server) {
    let (shop, console) = with_orders(server).await;
    let operation = console.operation(CLOSE_ALL).await;
    let watcher = client(&shop.server, USER).await;
    let (rows, orders) = (page("true"), table("public", "orders"));
    console.session.browse(&rows).await.unwrap();
    console.session.describe(&orders).await.unwrap();
    console.preview_of(operation.clone()).await.unwrap();
    let counted = counting("true");
    console.session.count(&counted).await.unwrap();
    assert_eq!(count(&watcher, "true").await, 5);
    shop.admin.batch_execute(LOCK).await.unwrap();
    let dropped = async {
        for round in 0..30 {
            let moment = Duration::from_millis(100 + round);
            tokio::join!(
                drop_after(moment, console.session.browse(&rows)),
                drop_after(moment, console.session.count(&counted)),
                drop_after(moment, console.session.describe(&orders)),
                drop_after(moment, console.save(vec![close(1)])),
                drop_after(moment, console.preview_of(operation.clone())),
            );
        }
    };
    let mut dropped = pin!(dropped);
    let mut most = 0;
    loop {
        tokio::select! {
            () = &mut dropped => break,
            open = count(&watcher, "true") => most = most.max(open),
        }
    }
    assert_eq!(most, 5);
    shop.admin.batch_execute("rollback").await.unwrap();
    until(&watcher, ("state = 'active'", 0)).await;
    let saved = timeout(SOON, console.save(vec![close(1)])).await;
    assert_eq!(saved.unwrap(), Ok(()));
}

/// The first page goes on for a second after its cancel.
async fn the_next_connection_waits_for_the_stopped_one(server: Server) {
    let (shop, console) = with_orders(server).await;
    let stubborn = "create function stubborn() returns boolean language plpgsql stable as $$ begin
        perform pg_sleep(600); return true;
        exception when query_canceled then perform pg_sleep(1); return true; end $$";
    shop.admin.batch_execute(stubborn).await.unwrap();
    let slow = page("stubborn()");
    tokio::select! {
        page = console.session.browse(&slow) => panic!("{page:?}"),
        () = until(&shop.admin, ("wait_event = 'PgSleep'", 1)) => {}
    }
    let next = page("true");
    let mut next = pin!(timeout(SOON, console.session.browse(&next)));
    loop {
        tokio::select! {
            page = &mut next => {
                page.unwrap().unwrap();
                break;
            }
            open = count(&shop.admin, "true") => assert!(open <= 2, "{open}"),
        }
    }
}

async fn a_lookup_nobody_waits_for_ends(server: Server) {
    let (shop, console) = with_orders(server).await;
    let watcher = client(&shop.server, USER).await;
    let lock = "begin; lock table pg_catalog.pg_policy in access exclusive mode";
    shop.admin.batch_execute(lock).await.unwrap();
    drop_after(TO_WAKE_UP, console.operation("select nap(1)")).await;
    assert_eq!(count(&watcher, "wait_event_type = 'Lock'").await, 1);
    sleep(Duration::from_secs(10)).await;
    assert_eq!(count(&watcher, "wait_event_type = 'Lock'").await, 0);
}

async fn drop_after<T>(moment: Duration, call: impl Future<Output = T>) {
    assert!(timeout(moment, call).await.is_err());
}
