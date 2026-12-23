//! What is labelled Read must be able to run in a read-only transaction.
//!
//! The functions in here are honest about being `stable`. For one that is not, the label is
//! Read with `HiddenEffects` and only the transaction stops it.

use datawicket_core::{
    engine::{EngineError, RunRequest},
    operation::Risk,
};
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};
use tokio_postgres::error::SqlState;

use super::{
    console::{Admits, Console},
    labels, on_each_version,
    server::Server,
};

on_each_version!(reads_never_fail_as_writes);

const CASES: usize = 1_000;
const SETUP: &str = "
    create function honest(int) returns int language sql stable as 'select $1';
    insert into orders (customer_id, status, total)
        select null, 'open', id from generate_series(1, 3) id;
    insert into parent values (1); insert into parent_of_guarded values (1)";

#[derive(Default)]
struct Tally {
    reads_that_ran: usize,
    refused_writes: usize,
}

async fn reads_never_fail_as_writes(server: Server) {
    let console = Console::open(&server).await;
    console.setup(labels::SCHEMA).await;
    console.setup(SETUP).await;
    let mut tally = Tally::default();
    for source in sources() {
        let gate = Admits::first(usize::MAX);
        let request = RunRequest {
            read_only: true,
            gate: gate.clone(),
            ..console.request(&source)
        };
        let outcome = console.run_request(request).await;
        let is_refused_write = matches!(
            &outcome.result,
            Err(EngineError::Query { code: Some(code), .. }) if code == SqlState::READ_ONLY_SQL_TRANSACTION.code()
        );
        let read = gate.asked().iter().all(|asked| asked.risk == Risk::Read);
        assert!(!(read && is_refused_write), "{source}");
        tally.reads_that_ran += usize::from(read && outcome.result.is_ok());
        tally.refused_writes += usize::from(is_refused_write);
    }
    // Otherwise the statements above prove little.
    assert!(
        tally.reads_that_ran > CASES / 10,
        "{}",
        tally.reads_that_ran
    );
    assert!(
        tally.refused_writes > CASES / 10,
        "{}",
        tally.refused_writes
    );
}

/// The same ones every time, so a failure here is never about luck.
fn sources() -> impl Iterator<Item = String> {
    let rng = TestRng::deterministic_rng(RngAlgorithm::ChaCha);
    let mut runner = TestRunner::new_with_rng(Config::default(), rng);
    let statements = statement();
    (0..CASES).map(move |_| statements.new_tree(&mut runner).unwrap().current())
}

fn one_of(choices: &'static [&'static str]) -> impl Strategy<Value = String> + Clone {
    prop::sample::select(choices).prop_map(str::to_owned)
}

/// Puts what it is given in the place of each `?`.
fn fill(template: &str, parts: &[String]) -> String {
    let mut parts = parts.iter().cycle();
    template
        .split_inclusive('?')
        .map(|piece| match piece.strip_suffix('?') {
            Some(before) => format!("{before}{}", parts.next().unwrap()),
            None => piece.to_owned(),
        })
        .collect()
}

fn filled(
    templates: &'static [&'static str],
    part: impl Strategy<Value = String> + 'static,
) -> impl Strategy<Value = String> {
    let parts = prop::collection::vec(part, 3);
    (prop::sample::select(templates), parts).prop_map(|(template, parts)| fill(template, &parts))
}

/// Numbers, where `t` is a row with an `id`.
const HARMLESS: &[&str] = &[
    "1",
    "t.id",
    "t.id",
    "null::int",
    "honest(1)",
    "random()::int",
    "length('delete')",
    "(select count(*)::int from orders)",
    "txid_current()::text::int",
    "'2'::int",
];
const EFFECTS: &[&str] = &[
    "evil()",
    "nextval('orders_id_seq')::int",
    "setval('orders_id_seq', 5)::int",
    "lo_create(0)::text::int",
    "lo_unlink(1)",
    "'1'::checked",
    "(1 <=> 2)",
    "(1).evil",
    "takes_checked(1)",
    "with_a_body()",
    "tally(1)",
    "folded()",
    "(1 ||| 2)",
    "(not (1 === 2))::int",
    "(select (coalesce(p, '(1)')).amount::int from priced p limit 1)",
    "(select count(*)::int from priced p where p = '(1)')",
    "(jsonb_populate_record(null::priced, '{\"amount\": 1}')).amount::int",
    "(select e from evil_view limit 1)",
];
const NUMBERS: &[&str] = &[
    "(? + ?)",
    "abs(?)",
    "coalesce(?, ?)",
    "(case when ? > 1 then ? else ? end)",
    "greatest(?, ?)",
    "(array[?, ?])[1]",
    "(select max(v) from (values (?), (?)) as s (v))",
    "(? in (?, ?))::int",
    "(? between ? and ?)::int",
    "(row(?, 1) = row(?, 1))::int",
    "(? is not distinct from ?)::int",
    "(not (? > 1) or ? < 1)::int",
    "nullif(?, ?)",
    "honest(?)",
    "(? = any (array[?]))::int",
    "jsonb_array_length(jsonb_build_array(?, ?))",
    "evil(?)",
    "(?::checked + 1)",
    "(exists (select ?))::int",
    "(1 <=> ?)",
];
const QUERIES: &[&str] = &[
    "select ? as id from orders t",
    "select ? as id from orders t where ? > 0",
    "select ? as id from orders t order by ? limit 2",
    "select ? as id from orders t limit (select abs(1) + coalesce(?, 0) from orders t limit 1)",
    "select distinct ? as id from open_orders t",
    "select ? as id from evil_view t",
    "select ? as id from casting t",
    "select ? as id from casting_text t (id)",
    "select ? as id from json_rows t (id)",
    "select ? as id from locking t",
    "select ? as id from generate_series(1, 2) as t (id)",
    "select ? as id from parent t",
    "select ? as id from split t",
    "select ? as id from indexed t",
    "select ? as id from screened_early t",
    "select ? as id from negated t",
    "select max(?)::int as id from orders t group by ? having count(*) > 0",
    "select (sum(?) over (order by ?))::int as id from orders t",
    "select ? as id from orders t union all select ? from orders t",
    "select ? as id from orders t except select ? from watched t",
    "select t.id from orders o cross join lateral (select o.id + ? as id from orders t) t",
    "select ? as id from orders t join orders o on o.id = ?",
    "select ? as id from orders t tablesample bernoulli (100)",
    "select ? as id from parent_of_guarded t for update",
    "select ? as id from (select * from orders for share) t",
    "with recursive n as (select ? as id from orders t union select id + 1 from n where id < 3)
     select ? as id from n t",
    "select count(*) filter (where ? > 0)::int as id from orders t",
];
const NESTED: &[&str] = &[
    "select t.id + 1 as id from (?) t",
    "with q as (?) select t.id from q t",
    "with q as materialized (?) select 1 as id",
    "(?) union (?)",
    "(?) order by 1 limit 1",
    "select t.id from orders t where t.id in (?)",
    "select (select t.id from (?) t limit 1) as id",
    "select cardinality(array(?)) as id",
];
/// With an `id` for a `with` query above them.
const CHANGES: &[&str] = &[
    "insert into orders as t (id) ? on conflict (id) do nothing returning t.id",
    "insert into orders as t (id) ? on conflict (id) do update set total = 1 returning t.id",
    "update orders t set total = (select x.id from (?) x limit 1) returning t.id",
    "update watched t set id = 2 where t.id in (?) returning t.id",
    "insert into filled as t (id) ? returning t.id",
    "update computed t set id = 2 where t.id in (?) returning t.id",
    "insert into copied as t (id) ? returning t.id",
    "insert into screened as t (id) ? returning t.id",
    "delete from orders t where t.id in (?) returning t.id",
    "delete from orders t using (?) o where o.id = t.id and false returning t.id",
];
const AROUND_CHANGES: &[&str] = &[
    "?",
    "with w as (?) select t.id from w t",
    "with w as (?) select 1",
    "with w as (?), v as (?) select t.id from v t",
    "copy (?) to stdout",
];
const STATEMENTS: &[&str] = &[
    "create table notes as ?",
    "create temp table notes as ?",
    "create view notes as ?",
    "declare c cursor for ?",
    "prepare p as ?",
    "select * into notes from (?) t",
    "copy (?) to stdout",
    "insert into orders (id) ?",
    "create materialized view notes as ?",
    "merge into orders t using (?) q on q.id = t.id when matched then delete",
    "merge into orders t using (?) q on q.id = t.id when matched then do nothing",
    "values ((select t.id from (?) t limit 1))",
];
const EXPLAINED: &[&str] = &[
    "explain ?",
    "explain analyze ?",
    "explain (costs off, analyze true) ?",
    "explain (analyze off) ?",
    "explain (verbose) ?",
    "explain select '{1}'::checked[] where exists (?)",
];
const FIXED: &[&str] = &[
    "table orders",
    "show search_path",
    "truncate orders",
    "refresh materialized view order_totals",
    "lock table orders in share mode",
    "call archive()",
    "do $$ begin perform evil(); end $$",
    "comment on table orders is 'x'",
    "analyze orders",
    "set work_mem to '1MB'",
    "reindex table orders",
    "notify orders",
    "drop table orders",
    "execute p",
    "copy orders to stdout",
];

fn number() -> impl Strategy<Value = String> + Clone {
    let leaf = prop_oneof![12 => one_of(HARMLESS), 1 => one_of(EFFECTS)];
    leaf.prop_recursive(3, 8, 3, |inner| filled(NUMBERS, inner))
}

fn query() -> impl Strategy<Value = String> + Clone {
    filled(QUERIES, number())
        .boxed()
        .prop_recursive(2, 4, 2, |inner| filled(NESTED, inner))
}

fn statement() -> impl Strategy<Value = String> {
    let change = filled(AROUND_CHANGES, filled(CHANGES, query())).boxed();
    let plain = prop_oneof![
        6 => query(),
        2 => change,
        2 => filled(STATEMENTS, query()),
    ]
    .boxed();
    prop_oneof![
        8 => plain.clone(),
        2 => filled(EXPLAINED, plain),
        1 => one_of(FIXED),
    ]
}
