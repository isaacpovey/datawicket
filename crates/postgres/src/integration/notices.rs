use std::time::Duration;

use datawicket_core::value::Value;
use tokio::time::timeout;

use super::{
    console::{Console, Outcome, plain},
    on_each_version,
    server::Server,
};

on_each_version!(
    in_order,
    large_ones_hold_the_server_back,
    close_with_some_pending,
    while_connecting,
);

const A_SECOND: Duration = Duration::from_secs(1);

async fn in_order(server: Server) {
    let console = Console::open(&server).await;
    let source = "do $$ begin for i in 1..100 loop raise notice 'packed %', i; end loop; end $$";
    let expected: Vec<_> = (1..=100).map(|index| format!("packed {index}")).collect();
    assert_eq!(console.run(source).await.notices, expected);
}

/// Were they all kept on our side, the server would be done long before anyone reads.
async fn large_ones_hold_the_server_back(server: Server) {
    let console = Console::open(&server).await;
    let source = "do $$ begin for i in 1..64 loop
         raise notice '%', repeat('x', 2097152); end loop; end $$";
    let handle = console.session.run(console.request(source)).await.unwrap();
    tokio::time::sleep(3 * A_SECOND).await;
    let waiting = "select count(*) from pg_stat_activity where wait_event = 'ClientWrite'";
    assert_eq!(console.other_tab().value(waiting).await, Value::Int64(1));

    let outcome = Outcome::of(handle).await;
    outcome.result.unwrap();
    let sizes: Vec<_> = outcome.notices.iter().map(String::len).collect();
    assert_eq!(sizes, [2_097_152; 64]);
}

/// A listening connection hears of its own internal transactions while idle.
async fn close_with_some_pending(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("listen orders; set client_min_messages = debug5")
        .await;
    let other = console.other_tab();
    for _ in 0..50 {
        other.setup("notify orders").await;
    }
    tokio::time::sleep(A_SECOND).await;
    let closing = console.session.close_tab(console.tab);
    timeout(A_SECOND, closing).await.unwrap();
}

async fn while_connecting(server: Server) {
    let mut request = plain(&server);
    request.connection.target.options = vec![(
        "options".to_owned(),
        "-c client_min_messages=debug5".to_owned(),
    )];
    let console = Console::connect(request).await.unwrap();
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}
