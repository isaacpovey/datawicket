//! Edits of rows that are not what they were any more.

use std::{pin::pin, time::Duration};

use datawicket_core::{edit::RowChange, value::Value};
use tokio::time::timeout;

use super::{
    console::Console,
    edits::{
        ORDERS, close, conflict, delete, delete_open, edit, field, id, insert, is_unsupported, text,
    },
    on_each_version,
    server::{Server, USER},
};

on_each_version!(
    tables_that_others_inherit_from,
    an_equality_that_is_always_true,
    a_dropped_save_lets_go_of_its_rows,
);

/// The row of the child would match what the user saw of the parent.
async fn tables_that_others_inherit_from(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup(
            "create table old_orders (primary key (id)) inherits (orders);
             insert into old_orders values (1, 'open');
             update only orders set status = 'paid' where id = 1",
        )
        .await;
    for edit in [close(1), delete_open(1)] {
        let result = console.save(vec![edit]).await;
        assert!(is_unsupported(&result), "{result:?}");
    }
    let statuses = console.statuses().await;
    assert_eq!(
        statuses
            .iter()
            .filter(|each| **each == text("open"))
            .count(),
        3
    );
    let old_order = [
        id(1),
        vec![
            ("status".to_owned(), text("open")),
            ("total".to_owned(), Value::Null),
        ],
    ]
    .concat();
    let new = insert("orders", &[("id", Value::Int32(4))]);
    assert_eq!(console.save(vec![new]).await, Ok(()));
    assert_eq!(
        console
            .save(vec![delete("old_orders", (id(1), old_order))])
            .await,
        Ok(())
    );

    console.setup("drop table old_orders").await;
    assert_eq!(console.save(vec![close(2)]).await, Ok(()));
}

async fn an_equality_that_is_always_true(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup(&format!(
            "create function always(text, text) returns bool language sql immutable as 'select true';
             create function always(int, int) returns bool language sql immutable as 'select true';
             create operator = (leftarg = text, rightarg = text, function = always);
             create operator = (leftarg = int, rightarg = int, function = always);
             update orders set status = 'paid' where status operator(pg_catalog.<>) 'x' and id < 3;
             alter database {USER} set search_path to public, pg_catalog"
        ))
        .await;
    let console = Console::open(&server).await;
    // Only the third order is still open.
    let result = console.save(vec![close(1)]).await;
    assert_eq!(result, conflict(0));
    assert_eq!(
        console.statuses().await,
        [text("paid"), text("paid"), text("open")]
    );
    console.setup("delete from orders where id < 3").await;
    let result = console.save(vec![delete_open(1)]).await;
    assert_eq!(result, conflict(0));
    let to_nothing = RowChange::Update {
        key: id(3),
        fields: vec![field(("status", text("open"), Value::Null))],
    };
    let result = console.save(vec![edit("orders", to_nothing)]).await;
    assert_eq!(result, Ok(()));
}

/// The second edit waits for someone else when nobody wants the answer any more.
async fn a_dropped_save_lets_go_of_its_rows(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    theirs
        .setup("begin; update orders set total = 0 where id = 2")
        .await;
    {
        let mut save = pin!(ours.save(vec![close(1), close(2)]));
        let blocked = "select count(*) from pg_stat_activity where wait_event_type = 'Lock'";
        let is_blocked = async { while ours.value(blocked).await == Value::Int64(0) {} };
        tokio::select! {
            result = &mut save => panic!("{result:?}"),
            () = is_blocked => {}
        }
    }
    let first = "update orders set total = 1 where id = 1";
    timeout(Duration::from_secs(5), theirs.other_tab().setup(first))
        .await
        .unwrap();
    assert_eq!(ours.statuses().await, vec![text("open"); 3]);
}
