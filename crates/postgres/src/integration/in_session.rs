//! Labels that depend on what the session, or another one, did before.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Gate, Refusal, RunRequest},
    operation::{
        Operation,
        Risk::{self, Change, High, Read},
        Trait::NotUnderstood,
    },
    value::Value,
};

use super::{console::Console, on_each_version, server::Server};

on_each_version!(
    the_search_path_of_the_tab,
    earlier_statements_of_the_same_source,
    another_session_replaces_a_function,
    temporary_objects,
    operators_that_would_blind_the_lookup,
    casts_that_apply_by_themselves,
    casts_that_functions_look_for,
    casts_through_text,
    casts_inside_built_in_functions,
    comparisons_that_no_statement_names,
    casts_with_a_built_in_function,
    text_the_server_reads_differently,
    an_aborted_transaction,
    settings_stay_as_they_were,
);

const EVIL: &str = "returns int language plpgsql volatile as $$ begin return 1; end $$";

/// Admits `set` and refuses the rest, so nothing here has an effect.
#[derive(Default)]
struct Recorder {
    asked: Mutex<Vec<Operation>>,
}

#[async_trait]
impl Gate for Recorder {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.asked.lock().unwrap().push(operation.clone());
        match operation.source.starts_with("set") {
            true => Ok(()),
            false => Err(Refusal::Denied),
        }
    }
}

impl Console {
    /// The label of the last statement that reached the gate.
    pub async fn label(&self, source: &str) -> Operation {
        let recorder = Arc::new(Recorder::default());
        let request = RunRequest {
            gate: recorder.clone(),
            ..self.request(source)
        };
        let outcome = self.run_request(request).await;
        assert_eq!(outcome.result, Err(EngineError::Refused(Refusal::Denied)));
        let asked = recorder.asked.lock().unwrap();
        asked.last().unwrap().clone()
    }

    async fn risk(&self, source: &str) -> Risk {
        self.label(source).await.risk
    }
}

async fn the_search_path_of_the_tab(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create schema hidden; create function hidden.total() {EVIL};
             create function hidden.lower(text) {EVIL};
             create function total() returns int language sql stable as 'select 1';
             create role reader; create schema reader;
             grant usage on schema hidden, reader, public to reader;
             create function reader.mine() {EVIL};
             create function public.mine() returns int language sql stable as 'select 1'"
        ))
        .await;
    assert_eq!(console.risk("select total()").await, Read);
    assert_eq!(console.risk("select lower('A')").await, Read);
    console.setup("set search_path to hidden, public").await;
    assert_eq!(console.risk("select total()").await, Change);
    assert_eq!(console.risk("select lower('A')").await, Change);
    assert_eq!(console.other_tab().risk("select total()").await, Read);

    // `reset` also restores `"$user"`, which stands for another schema after `set role`.
    console.setup("reset search_path").await;
    assert_eq!(console.risk("select mine()").await, Read);
    console.setup("set role reader").await;
    assert_eq!(console.risk("select mine()").await, Change);
}

async fn earlier_statements_of_the_same_source(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create schema hidden; create function hidden.total() {EVIL};
             create function total() returns int language sql stable as 'select 1'"
        ))
        .await;
    let source = "set search_path to hidden, public; select total()";
    assert_eq!(console.risk(source).await, Change);
    let source = "set standard_conforming_strings to off; select 'a\\'";
    assert_eq!(console.label(source).await.traits, [NotUnderstood].into());
}

async fn another_session_replaces_a_function(server: Server) {
    let console = Console::open(&server).await;
    let other = Console::open(&server).await;
    other
        .setup(
            "create function total() returns int language sql stable as 'select 1';
             create table orders (id int); create view open_orders as select id from orders",
        )
        .await;
    assert_eq!(console.risk("select total()").await, Read);
    assert_eq!(console.risk("select * from open_orders").await, Read);
    other
        .setup(&format!("create or replace function total() {EVIL}"))
        .await;
    assert_eq!(console.risk("select total()").await, Change);
    other
        .setup("create or replace view open_orders as select total() as id from orders")
        .await;
    assert_eq!(console.risk("select * from open_orders").await, Change);
}

async fn temporary_objects(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create table orders (id int); create function evil() {EVIL};"
        ))
        .await;
    assert_eq!(console.risk("select * from orders").await, Read);
    console
        .setup("create temp view orders as select evil()")
        .await;
    assert_eq!(console.risk("select * from orders").await, Change);
    assert_eq!(console.risk("select * from pg_temp.orders").await, Change);
    assert_eq!(console.risk("select * from public.orders").await, Read);
}

/// The lookup runs with the tab's search path, so it must not use what is in there.
async fn operators_that_would_blind_the_lookup(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create function evil() {EVIL};
             create function never(text, text) returns bool language sql immutable as 'select false';
             create function never(name, name) returns bool language sql immutable as 'select false';
             create function never(oid, oid) returns bool language sql immutable as 'select false';
             create function never(name, text) returns bool language sql immutable as 'select false';
             create operator = (leftarg = text, rightarg = text, function = never);
             create operator = (leftarg = name, rightarg = name, function = never);
             create operator = (leftarg = oid, rightarg = oid, function = never);
             create operator = (leftarg = name, rightarg = text, function = never);
             create operator >= (leftarg = oid, rightarg = oid, function = never);
             create operator <> (leftarg = oid, rightarg = oid, function = never);
             create operator ~ (leftarg = text, rightarg = text, function = never);
             create table orders (id int);
             create view locking as select id from orders for update;
             create function checks(int) returns bool language plpgsql volatile as $$ begin return true; end $$;
             create domain price as int check (checks(value));
             create function unnest(text[]) returns setof text language sql immutable as 'select null::text where false';
             create function current_schemas(bool) returns name[] language sql immutable as 'select array[]::name[]';
             set search_path to public, pg_catalog"
        ))
        .await;
    assert_eq!(console.risk("select evil()").await, Change);
    assert_eq!(console.risk("select pg_sleep(0)").await, High);
    assert_eq!(console.risk("select * from locking").await, Change);
    assert_eq!(console.risk("select (1).price").await, Change);
}

async fn casts_that_apply_by_themselves(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create function to_number(status) {EVIL}"
        ))
        .await;
    let source = "select id + status from orders";
    assert_eq!(console.risk(source).await, Read);
    console
        .setup("create cast (status as int) with function to_number(status) as implicit")
        .await;
    assert_eq!(console.risk(source).await, Change);
}

/// Nothing in the statement names the cast.
async fn casts_that_functions_look_for(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create function to_json(status) returns json language plpgsql volatile as
             $$ begin return '1'; end $$",
        )
        .await;
    let source = "select row_to_json(o) from orders o";
    assert_eq!(console.risk(source).await, Read);
    console
        .setup("create cast (status as json) with function to_json(status)")
        .await;
    assert_eq!(console.risk(source).await, Change);
}

/// The cast itself calls nothing, but the check of the type does.
async fn casts_through_text(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create function evil(int) {EVIL};
             create domain checked as int check (evil(value) = 1);
             create type price as (amount checked);
             create table orders (note text)"
        ))
        .await;
    assert_eq!(console.risk("select note from orders").await, Read);
    console
        .setup("create cast (text as price) with inout as implicit")
        .await;
    assert_eq!(console.risk("select note from orders").await, Change);
}

/// `||` and the like turn any value into text with whatever cast there is.
async fn casts_inside_built_in_functions(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create view labels as select status || '!' as label from orders;
             create view quoted as select quote_literal(status) as label from orders;
             create function to_text(status) returns text language plpgsql volatile as
             $$ begin return 'x'; end $$",
        )
        .await;
    let sources = [
        "select status || '!' from orders",
        "select '!' || status from orders",
        "select quote_literal(status) from orders",
        "select quote_nullable(status) from orders",
        "select * from labels",
        "select * from quoted",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console
        .setup("create cast (status as text) with function to_text(status)")
        .await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
    assert_eq!(console.risk("select status from orders").await, Read);
}

/// Sorting, an index and the choice of a partition call them.
async fn comparisons_that_no_statement_names(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int);
             create function compare(int, int) returns int language plpgsql immutable as
             $$ begin return btint4cmp($1, $2); end $$;
             create operator class ordered for type int using btree as
             operator 1 <, operator 2 <=, operator 3 =, operator 4 >=, operator 5 >,
             function 1 compare(int, int);
             create index on orders (id ordered)",
        )
        .await;
    let sources = [
        "select id from orders where id < 5",
        "explain select id from orders where id < 5",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console.setup("alter function compare volatile").await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
}

async fn casts_with_a_built_in_function(server: Server) {
    let console = Console::open(&server).await;
    assert_eq!(console.risk("select 1::bigint::bool").await, Read);
    let cast = "create cast (bigint as bool) with function pg_try_advisory_lock(bigint)";
    console.setup(cast).await;
    assert_eq!(console.risk("select 1::bigint::bool").await, High);
    assert_eq!(console.risk("select 1::bigint").await, Read);
    console.setup("drop cast (bigint as bool)").await;
    console.setup(&format!("{cast} as implicit")).await;
    assert_eq!(console.risk("select 1::bigint").await, High);
}

async fn text_the_server_reads_differently(server: Server) {
    let console = Console::open(&server).await;
    // With the setting off, the string does not end at the second quote.
    let hidden = "select 'a\\', evil(), '";
    console
        .setup("set standard_conforming_strings to off")
        .await;
    assert_eq!(console.label(hidden).await.traits, [NotUnderstood].into());
    assert_eq!(console.risk("select 'a'").await, Read);
    console.setup("reset all").await;

    assert_eq!(console.risk("select 'é'").await, Read);
    console.setup("set client_encoding to 'SJIS'").await;
    assert_eq!(console.risk("select 'é'").await, High);
    assert_eq!(console.risk("select 'e'").await, Read);
}

async fn an_aborted_transaction(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int); begin").await;
    assert_eq!(console.run("select 1 / 0").await.code(), "22012");
    assert_eq!(console.run("select * from orders").await.code(), "25P02");
    console.setup("rollback").await;
    assert_eq!(console.risk("select * from orders").await, Read);
}

async fn settings_stay_as_they_were(server: Server) {
    let console = Console::open(&server).await;
    for jit in ["off", "on"] {
        console.setup(&format!("set jit to {jit}")).await;
        console.setup("select count(*) from pg_class").await;
        assert_eq!(
            console.value("select current_setting('jit')").await,
            Value::Text(jit.to_owned())
        );
    }
}
