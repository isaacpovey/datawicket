use std::{collections::BTreeSet, num::NonZeroU32, sync::Arc, time::Duration};

use datawicket_core::{
    browse::{BrowseRequest, Page, PageContent, PageKey, Sort},
    catalog::{ObjectKind, ObjectRef},
    engine::{EngineError, Session},
    value::Value,
};
use tokio::time::{Instant, sleep, timeout};

use super::shop::{NAP, Shop, object, open, table};
use crate::integration::{console::plain, on_each_version, server::Server};

on_each_version!(
    newest_first,
    while_another_session_writes,
    order_of_a_column,
    every_kind_of_table,
    unique_by_other_rules,
    a_composite_column,
    filters,
    what_a_filter_may_not_do,
    a_page_too_large,
    a_page_that_takes_too_long,
);

pub fn request(object: ObjectRef, limit: u32) -> BrowseRequest {
    BrowseRequest {
        object,
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn sorted(request: BrowseRequest, sort: Sort) -> BrowseRequest {
    BrowseRequest {
        sort: Some(sort),
        ..request
    }
}

fn ascending(name: &str) -> Sort {
    Sort {
        path: vec![name.to_owned()],
        descending: false,
    }
}

fn descending(name: &str) -> Sort {
    Sort {
        descending: true,
        ..ascending(name)
    }
}

pub fn filtered(request: BrowseRequest, filter: &str) -> BrowseRequest {
    BrowseRequest {
        filter: Some(filter.to_owned()),
        ..request
    }
}

fn rows(page: Page) -> (Vec<Vec<Value>>, Option<PageKey>) {
    let PageContent::Rows { columns, rows } = page.content else {
        panic!("Postgres has no documents");
    };
    assert!(rows.iter().all(|row| row.len() == columns.len()));
    (rows, page.next)
}

pub fn goes_further_than_a_read(refused: &Result<Page, EngineError>) -> bool {
    matches!(refused, Err(EngineError::Query { code: Some(code), .. }) if code == "25006")
}

/// Every page, in order.
async fn read_all(session: &Arc<dyn Session>, first: BrowseRequest) -> Vec<Vec<Value>> {
    let limit = first.limit.get().try_into().unwrap();
    let mut request = first;
    let mut all = vec![];
    loop {
        let (rows, next) = rows(session.browse(&request).await.unwrap());
        assert!(rows.len() <= limit);
        all.extend(rows);
        if next.is_none() {
            return all;
        }
        assert_ne!(next, request.after, "pages move on");
        request.after = next;
    }
}

fn first_column(rows: &[Vec<Value>]) -> Vec<Value> {
    rows.iter().map(|row| row[0].clone()).collect()
}

fn int32_ids(rows: &[Vec<Value>]) -> Vec<i32> {
    let ids = rows.iter().map(|row| {
        let Value::Int32(id) = row[0] else {
            panic!("ids are numbers");
        };
        id
    });
    ids.collect()
}

fn int64s(range: impl IntoIterator<Item = i64>) -> Vec<Value> {
    range.into_iter().map(Value::Int64).collect()
}

fn int32s(range: impl IntoIterator<Item = i32>) -> Vec<Value> {
    range.into_iter().map(Value::Int32).collect()
}

async fn newest_first(server: Server) {
    let shop = Shop::seed(server).await;
    let orders = request(table("public", "orders"), 200);
    let first = shop.session.browse(&orders).await.unwrap();
    assert_eq!(first.order_at_first, Some(descending("id")));
    let (first, next) = rows(first);
    assert_eq!(first_column(&first), int64s((90_213..=90_412).rev()));
    let second = BrowseRequest {
        after: next,
        ..orders
    };
    let (second, _) = rows(shop.session.browse(&second).await.unwrap());
    assert_eq!(first_column(&second), int64s((90_013..=90_212).rev()));

    let stores = request(table("public", "stores"), 36);
    let (stores, next) = rows(shop.session.browse(&stores).await.unwrap());
    assert_eq!((stores.len(), next), (36, None));
}

/// Adds and removes rows on both sides of where a page ended, and the row it ended on.
const WRITE: &str = "
insert into carts select i * 10 + 1 + $round % 8, i % 3 from generate_series(1, 300) as i on conflict do nothing;
delete from carts where id % 10 <> 0 and id % 3 = 0;
delete from carts where id % 70 = 0 and id = $last";

/// Rows that were there from start to end are seen once, whatever happens around them.
async fn while_another_session_writes(server: Server) {
    let shop = Shop::empty(server).await;
    let create = "create table carts (id int primary key, total int);
        insert into carts select i * 10, i % 3 from generate_series(1, 300) as i";
    shop.admin.batch_execute(create).await.unwrap();
    let kept: BTreeSet<i32> = (1..=300)
        .map(|i| i * 10)
        .filter(|id| id % 70 != 0)
        .collect();
    let carts = || request(table("public", "carts"), 7);
    for request in [
        carts(),
        sorted(carts(), ascending("total")),
        sorted(carts(), descending("total")),
    ] {
        let seen = read_while_writing(&shop, request).await;
        let different: BTreeSet<_> = seen.iter().copied().collect();
        assert_eq!(different.len(), seen.len(), "no row twice");
        assert!(different.is_superset(&kept), "no row left out");
        let reset = "delete from carts where id % 10 <> 0";
        shop.admin.batch_execute(reset).await.unwrap();
    }
}

async fn read_while_writing(shop: &Shop, first: BrowseRequest) -> Vec<i32> {
    let mut request = first;
    let mut seen = vec![];
    loop {
        let (page, next) = rows(shop.session.browse(&request).await.unwrap());
        seen.extend(int32_ids(&page));
        let Some(key) = next else { return seen };
        request.after = Some(key);
        let last = seen.last().unwrap().to_string();
        let write = WRITE
            .replace("$round", &seen.len().to_string())
            .replace("$last", &last);
        shop.admin.batch_execute(&write).await.unwrap();
    }
}

/// Paging gives what one long query would, in the same order.
async fn order_of_a_column(server: Server) {
    let shop = Shop::empty(server).await;
    let create = include_str!("lamps.sql");
    shop.admin.batch_execute(create).await.unwrap();
    let columns = "select attname::text, quote_ident(attname) from pg_attribute
        where attrelid = 'lamps'::regclass and attnum > 0 order by attnum";
    for column in shop.admin.query(columns, &[]).await.unwrap() {
        let (name, quoted): (String, String) = (column.get(0), column.get(1));
        for (sort, direction) in [(ascending(&name), "asc"), (descending(&name), "desc")] {
            let expected =
                format!("select id from lamps order by {quoted} {direction}, id {direction}");
            let expected = shop.admin.query(&expected, &[]).await.unwrap();
            let expected = int32s(expected.iter().map(|row| row.get(0)));
            for limit in [1, 7, 59, 60] {
                let request = sorted(request(table("public", "lamps"), limit), sort.clone());
                let read = read_all(&shop.session, request).await;
                assert_eq!(first_column(&read), expected, "{name} {direction} {limit}");
            }
        }
    }
}

async fn every_kind_of_table(server: Server) {
    let shop = Shop::seed(server).await;
    let fill = include_str!("rows.sql");
    shop.admin.batch_execute(fill).await.unwrap();
    composite_key(&shop).await;
    for (name, expected) in [
        ("visits", 30),
        ("people", 60),
        ("staff", 30),
        ("sessions", 30),
        ("nearly_keyed", 30),
    ] {
        let read = read_all(&shop.session, request(table("public", name), 7)).await;
        let different: BTreeSet<_> = read.iter().map(|row| format!("{row:?}")).collect();
        assert_eq!(
            (read.len(), different.len()),
            (expected, expected),
            "{name}"
        );
    }
    // A key of one table says nothing about the rows of the tables that inherit from it
    let both = read_all(&shop.session, request(table("public", "keyed_people"), 7)).await;
    let mut both = int32_ids(&both);
    both.sort_unstable();
    assert_eq!(both, (1..=30).flat_map(|id| [id, id]).collect::<Vec<_>>());

    let nothing = request(table("public", "nothing"), 7);
    assert_eq!(read_all(&shop.session, nothing).await, [[]; 0]);
    without_places(&shop).await;
}

async fn composite_key(shop: &Shop) {
    let lines = request(table(r#"Odd "Names"."#, "Order Lines"), 4);
    let lines = read_all(&shop.session, lines).await;
    let keys: Vec<_> = lines
        .iter()
        .map(|row| (row[0].clone(), row[1].clone()))
        .collect();
    let expected: Vec<_> = (1..=10)
        .rev()
        .flat_map(|order| [2, 1, 0].map(|line| (Value::Int64(order), Value::Int32(line))))
        .collect();
    assert_eq!(keys, expected);
}

async fn without_places(shop: &Shop) {
    for object in [
        object(ObjectKind::View, "public", "paid_orders"),
        table("public", "numbers"),
    ] {
        let first = request(object, 7);
        let (seven, next) = rows(shop.session.browse(&first).await.unwrap());
        assert_eq!(seven.len(), 7);
        assert!(next.is_some());
        let second = BrowseRequest {
            after: next,
            ..first
        };
        let refused = shop.session.browse(&second).await;
        assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    }
}

/// A unique index says nothing about ties when it compares in another way than `order by`.
async fn unique_by_other_rules(server: Server) {
    let shop = Shop::empty(server).await;
    let create = r#"
        create extension citext;
        create collation any_case (provider = icu, locale = 'und-u-ks-level2', deterministic = false);
        create table coupons (code text collate any_case not null);
        create unique index on coupons (code collate "C");
        create table tags (name citext not null);
        create unique index on tags (name text_ops);
        insert into coupons select v from unnest('{a,A,b,B,c,C}'::text[]) as v;
        insert into tags select v from unnest('{a,A,b,B,c,C}'::text[]) as v"#;
    shop.admin.batch_execute(create).await.unwrap();
    for name in ["coupons", "tags"] {
        let read = read_all(&shop.session, request(table("public", name), 1)).await;
        assert_eq!(read.len(), 6, "{name}");
    }
}

async fn a_composite_column(server: Server) {
    let shop = Shop::empty(server).await;
    let create = "create type place as (street text, city text);
        create table stores (id int primary key, place place);
        insert into stores values (1, null), (2, row(null, null)), (3, row('a', null))";
    shop.admin.batch_execute(create).await.unwrap();
    let by_place = sorted(request(table("public", "stores"), 1), ascending("place"));
    let refused = shop.session.browse(&by_place).await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
}

async fn filters(server: Server) {
    let shop = Shop::seed(server).await;
    let orders = || request(table("public", "orders"), 200);
    for (filter, expected) in [
        ("id = 90407", vec![90_407]),
        ("id = 90407 -- the big one", vec![90_407]),
        ("id = 1 or id = 90407", vec![90_407, 1]),
        ("id in (select max(id) from orders)", vec![90_412]),
        ("note = '''; drop table orders; --'", vec![]),
        (
            "metadata ->> 'coupon' = 'WINTER10' and id > 90400 and total > 2000",
            vec![90_407],
        ),
    ] {
        let read = read_all(&shop.session, filtered(orders(), filter)).await;
        assert_eq!(first_column(&read), int64s(expected), "{filter}");
    }
    // The filter holds on every page
    let paged = filtered(
        request(table("public", "orders"), 3),
        "id <= 10 or id = 90412",
    );
    let read = read_all(&shop.session, sorted(paged, ascending("note"))).await;
    assert_eq!(read.len(), 11);

    for (filter, code) in [
        ("1=1; drop table orders", "42601"),
        ("1=1) union select * from orders --", "42601"),
        ("missing = 1", "42703"),
        ("nextval('orders_id_seq') > 0", "25006"),
        ("setval('orders_id_seq', 1) > 0", "25006"),
    ] {
        let refused = shop.session.browse(&filtered(orders(), filter)).await;
        assert!(
            matches!(&refused, Err(EngineError::Query { code: Some(found), position: None, .. }) if found == code),
            "{filter}: {refused:?}"
        );
    }

    // The parser does not take a backslash for an escape, and this server does
    shop.admin
        .batch_execute("alter role shop set standard_conforming_strings = off")
        .await
        .unwrap();
    let session = open(plain(&shop.server)).await;
    let read = read_all(&session, filtered(orders(), "id = 1 and 'a' <> 'b'")).await;
    assert_eq!(first_column(&read), int64s([1]));
    let escaped = filtered(orders(), r"id = 1 and 'a\' <> ' or true --'");
    assert!(goes_further_than_a_read(&session.browse(&escaped).await));
}

async fn what_a_filter_may_not_do(server: Server) {
    let shop = Shop::seed(server).await;
    let pid = "select pg_backend_pid()";
    let pid: i32 = shop.admin.query_one(pid, &[]).await.unwrap().get(0);
    let stores = |filter: &str| filtered(request(table("public", "stores"), 1), filter);

    let kill = stores(&format!("pg_terminate_backend({pid})"));
    let refused = shop.session.browse(&kill).await;
    assert!(goes_further_than_a_read(&refused), "{refused:?}");
    shop.admin.batch_execute("select 1").await.unwrap();

    // What it sets is gone with its transaction
    let create = "create function wander() returns boolean language plpgsql stable as
        $$ begin perform set_config('search_path', 'billing', false); return true; end $$";
    shop.admin.batch_execute(create).await.unwrap();
    let set = stores("wander()");
    shop.session.browse(&set).await.unwrap();
    let orders = shop.session.completion_data(None).await.unwrap();
    assert_eq!(orders.objects[0].object.path[1], "public");
}

async fn a_page_too_large(server: Server) {
    let shop = Shop::empty(server).await;
    let create = "create table pages (id int primary key, body text);
        insert into pages select i, repeat('x', 30 * 1024 * 1024) from generate_series(1, 5) as i;
        create table books (body text);
        insert into books select repeat('x', 70 * 1024 * 1024)";
    shop.admin.batch_execute(create).await.unwrap();
    let pages = request(table("public", "pages"), 200);
    let (first, next) = rows(shop.session.browse(&pages).await.unwrap());
    assert_eq!((first.len(), next.is_some()), (2, true));
    let all = read_all(&shop.session, pages).await;
    assert_eq!(first_column(&all), int32s((1..=5).rev()));

    let books = request(table("public", "books"), 200);
    let refused = shop.session.browse(&books).await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    // The connection still works
    let soon = timeout(Duration::from_secs(5), shop.session.catalog()).await;
    assert_eq!(soon.unwrap().unwrap().len(), 3);
}

async fn a_page_that_takes_too_long(server: Server) {
    let shop = Shop::empty(server).await;
    let create = "create table carts as select 1 as id";
    shop.admin.batch_execute(create).await.unwrap();
    shop.admin.batch_execute(NAP).await.unwrap();
    let slow = filtered(request(table("public", "carts"), 1), "nap(600) is null");
    let quick = request(table("public", "carts"), 1);
    shop.session.browse(&quick).await.unwrap();
    // So that looking up the table takes a while too
    let lock = "begin; lock table pg_catalog.pg_index in access exclusive mode";
    shop.admin.batch_execute(lock).await.unwrap();
    let asked = Instant::now();
    let unlock = async {
        sleep(Duration::from_secs(5)).await;
        shop.admin.batch_execute("commit").await.unwrap();
    };
    let (refused, ()) = tokio::join!(shop.session.browse(&slow), unlock);
    assert!(
        matches!(refused, Err(EngineError::TimedOut(_))),
        "{refused:?}"
    );
    assert!(asked.elapsed() < Duration::from_secs(33));
    assert_eq!(shop.session.catalog().await.unwrap().len(), 3);
}
