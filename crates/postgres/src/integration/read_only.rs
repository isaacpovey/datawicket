use datawicket_core::{
    engine::{EngineError, RunRequest},
    value::Value,
};
use tokio_postgres::error::SqlState;

use super::{
    console::{Console, Outcome},
    on_each_version,
    server::Server,
};

on_each_version!(
    the_server_refuses_writes,
    no_way_out_of_the_transaction,
    no_transaction_of_the_user,
);

impl Console {
    /// The gate of a request allows everything.
    async fn read(&self, source: &str) -> Outcome {
        let request = RunRequest {
            read_only: true,
            ..self.request(source)
        };
        self.run_request(request).await
    }
}

async fn the_server_refuses_writes(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); insert into orders values (1)")
        .await;
    for source in [
        "delete from orders",
        "insert into orders values (2) returning id",
        "with gone as (delete from orders returning id) select * from gone",
        "drop table orders",
        "commit; delete from orders",
        "rollback; delete from orders",
        "set transaction read write; delete from orders",
        "set session characteristics as transaction read write; delete from orders",
        "set default_transaction_read_only to off; delete from orders",
    ] {
        assert_eq!(
            console.read(source).await.code(),
            SqlState::READ_ONLY_SQL_TRANSACTION.code(),
            "{source}"
        );
        assert_eq!(
            console.value("select count(*) from orders").await,
            Value::Int64(1)
        );
    }
    let outcome = console.read("select id from orders").await;
    outcome.result.unwrap();
    assert_eq!(outcome.rows, [[Value::Int32(1)]]);
}

/// Within one statement, which has only one transaction to break out of.
async fn no_way_out_of_the_transaction(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int); insert into orders values (1);
             create procedure clear_orders() language plpgsql as
             $$ begin commit; delete from orders; end $$;
             create function writable() returns bool language sql as
             $$ select set_config('transaction_read_only', 'off', true) = 'off' $$",
        )
        .await;
    for source in [
        "do $$ begin commit; delete from orders; end $$",
        "do $$ begin set transaction read write; delete from orders; end $$",
        "call clear_orders()",
        "delete from orders where writable()",
        "with open as materialized (select writable() as yes), gone as \
         (delete from orders where (select yes from open) returning id) select * from gone",
        "commit and chain; delete from orders",
    ] {
        assert!(console.read(source).await.result.is_err(), "{source}");
        assert_eq!(
            console.value("select count(*) from orders").await,
            Value::Int64(1)
        );
    }
}

async fn no_transaction_of_the_user(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int); begin").await;
    let outcome = console.read("delete from orders").await;
    assert!(matches!(outcome.result, Err(EngineError::Unsupported(_))));
}
