//! Counts, and the filters that are made from cells.

use std::slice::from_ref;

use datawicket_core::{
    browse::{BrowseRequest, Condition, CountRequest, FilterRequest, PageContent, Test},
    catalog::{ObjectKind, ObjectRef},
    engine::{EngineError, Session},
    value::Value,
};

use super::{
    browse::{filtered, request},
    shop::{Shop, object, table},
};
use crate::integration::{edited_values::TYPES, on_each_version, server::Server};

on_each_version!(exact_counts, the_value_of_a_cell_as_a_filter);

fn counting(object: ObjectRef, filter: Option<&str>) -> CountRequest {
    CountRequest {
        object,
        filter: filter.map(str::to_owned),
    }
}

async fn exact_counts(server: Server) {
    let shop = Shop::seed(server).await;
    let orders = || table("public", "orders");
    let paid = object(ObjectKind::View, "public", "paid_orders");
    for (object, filter, sql) in [
        (orders(), None, "orders"),
        (
            orders(),
            Some("id <= 10 or id = 90412 -- some"),
            "orders where id <= 10 or id = 90412",
        ),
        (orders(), Some("false"), "orders where false"),
        (paid, Some("true"), "paid_orders"),
    ] {
        let expected = format!("select count(*) from {sql}");
        let expected: i64 = shop.admin.query_one(&expected, &[]).await.unwrap().get(0);
        let counted = shop.session.count(&counting(object, filter)).await;
        assert_eq!(counted.unwrap(), expected.unsigned_abs(), "{sql}");
    }
    for (object, filter, code) in [
        (orders(), "1=1; drop table orders", "42601"),
        (orders(), "1=1) or (true", "42601"),
        (orders(), "missing = 1", "42703"),
        (orders(), "nextval('orders_id_seq') > 0", "25006"),
        (table("public", "paid_orders"), "true", "42P01"),
    ] {
        let refused = shop.session.count(&counting(object, Some(filter))).await;
        assert!(
            matches!(&refused, Err(EngineError::Query { code: Some(found), .. }) if found == code),
            "{filter}: {refused:?}"
        );
    }
}

fn on_value(test: Test) -> FilterRequest {
    FilterRequest {
        within: None,
        conditions: vec![Condition {
            path: vec!["value".to_owned()],
            test,
        }],
    }
}

/// The ids and values of the rows that the filter finds, and as many by counting.
async fn found(session: &dyn Session, asked: &FilterRequest) -> Vec<Vec<Value>> {
    let filter = session.filter_source(asked).unwrap();
    let cells = || table("public", "cells");
    let page: BrowseRequest = filtered(request(cells(), 9), &filter);
    let PageContent::Rows { rows, .. } = session.browse(&page).await.unwrap().content else {
        panic!("Postgres has no documents");
    };
    let count = session.count(&counting(cells(), Some(&filter))).await;
    assert_eq!(count, Ok(rows.len().try_into().unwrap()), "{filter}");
    rows
}

const MORE_TYPES: [(&str, &str, &str); 8] = [
    ("price", "(null, null)", "(null, 'EUR')"),
    ("float8", "'NaN'", "0"),
    ("text", r#"'it''s \ "odd" -- $1'"#, r"E'a\nb'"),
    ("date", "'infinity'", "'2024-01-01'"),
    ("json[]", "array['{\"a\": \"b,c\"}']::json[]", "'{}'"),
    ("timestamptz[]", "'{2024-02-29 12:00+02,null}'", "'{}'"),
    ("xid", "'7'", "'8'"),
    ("box", "'(1,1),(0,0)'", "'(3,3),(2,2)'"),
];

async fn the_value_of_a_cell_as_a_filter(server: Server) {
    let shop = Shop::empty(server).await;
    let types = "create extension citext;
        create type \"Order state\" as enum ('open', 'paid now');
        create domain quantity as int check (value > 0);
        create type price as (amount numeric, currency text)";
    shop.admin.batch_execute(types).await.unwrap();
    for (declared, one, other) in TYPES.iter().chain(&MORE_TYPES) {
        // `1.00` and `1.000`, or `abc` and `ABC`, are the same to the database
        let other = match *declared {
            "numeric" => "1.5",
            "citext" => "'other'",
            _ => other,
        };
        let create = format!(
            "drop table if exists cells;
             create table cells (id int primary key, value {declared});
             insert into cells values (1, {one}), (2, {other}), (3, null)"
        );
        shop.admin.batch_execute(&create).await.unwrap();
        let ids = async |test: Test| {
            let rows = found(&*shop.session, &on_value(test)).await;
            Vec::from_iter(rows.iter().map(|row| format!("{:?}", row[0])))
        };
        let is_null = found(&*shop.session, &on_value(Test::Is(Value::Null))).await;
        let has_value = found(&*shop.session, &on_value(Test::IsNot(Value::Null))).await;
        assert_eq!(is_null.len() + has_value.len(), 3, "{declared}");
        assert!(
            is_null.iter().all(|row| row[1] == Value::Null),
            "{declared}"
        );
        for row in has_value {
            let (id, value) = (format!("{:?}", row[0]), &row[1]);
            let same = ids(Test::Is(value.clone())).await;
            assert_eq!(same, from_ref(&id), "{declared}");
            let others = ids(Test::IsNot(value.clone())).await;
            assert_eq!(others.len(), 2, "{declared}");
            assert!(!others.contains(&id), "{declared}");
        }
    }
}
