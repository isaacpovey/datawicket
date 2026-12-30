use std::num::NonZeroU32;

use datawicket_core::{
    browse::{
        BrowseRequest, Condition, CountRequest, FilterRequest, Page, PageContent, PageKey, Sort,
        Test,
    },
    catalog::{ObjectKind, ObjectRef},
    engine::EngineError,
    value::Value,
};

use super::{
    console::{Console, object, table, text},
    on_each_version,
    server::Server,
};

on_each_version!(
    newest_first,
    every_order_shows_each_row_once,
    keys_of_every_type,
    without_a_key,
    filters,
    what_a_filter_may_not_do,
    a_filter_from_a_cell,
    counts,
    as_a_query,
);

fn request(object: ObjectRef, limit: u32) -> BrowseRequest {
    BrowseRequest {
        object,
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

fn sort((name, descending): (&str, bool)) -> Sort {
    Sort {
        path: vec![name.to_owned()],
        descending,
    }
}

fn rows(page: Page) -> (Vec<Vec<Value>>, Option<PageKey>) {
    let PageContent::Rows { columns, rows } = page.content else {
        panic!("SQL Server has no documents");
    };
    assert!(rows.iter().all(|row| row.len() == columns.len()));
    (rows, page.next)
}

async fn read_all((console, mut request): (&Console, BrowseRequest)) -> Vec<Vec<Value>> {
    let mut all = vec![];
    loop {
        let (rows, next) = rows(console.session.browse(&request).await.unwrap());
        all.extend(rows);
        if next.is_none() {
            return all;
        }
        assert_ne!(next, request.after, "pages move on");
        request.after = next;
    }
}

async fn newest_first(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int identity primary key, note varchar(9)); insert orders select top (250) 'a' from sys.all_columns")
        .await;
    let first = request(table(&server, "orders"), 100);
    let page = console.session.browse(&first).await.unwrap();
    assert_eq!(page.order_at_first, Some(sort(("id", true))));
    let (page, next) = rows(page);
    assert_eq!((page.len(), &page[0][0]), (100, &Value::Int32(250)));
    assert!(next.is_some());
    let all = read_all((&console, first)).await;
    let ids: Vec<_> = all.into_iter().map(|row| row[0].clone()).collect();
    assert_eq!(ids, (1..=250).rev().map(Value::Int32).collect::<Vec<_>>());
}

/// With nulls, with values that are equal, and with a key of two parts.
async fn every_order_shows_each_row_once(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table lines (order_id int, place smallint, status nvarchar(9), total money, primary key (order_id, place));
             insert lines select n / 3, n % 3, choose(n % 4 + 1, 'open', 'Open', 'closed'), nullif(n % 5, 0)
             from (select top (40) row_number() over (order by object_id) n from sys.all_columns) a",
        )
        .await;
    for name in ["order_id", "place", "status", "total"] {
        for descending in [false, true] {
            let direction = if descending { "desc" } else { "" };
            let second = format!("order_id {direction}, place {direction}");
            let order = match name {
                "order_id" => second,
                "place" => format!("place {direction}, order_id {direction}"),
                _ => format!("{name} {direction}, {second}"),
            };
            let expected = console
                .rows(&format!("select * from lines order by {order}"))
                .await;
            for limit in [1, 7, 40] {
                let sorted = BrowseRequest {
                    sort: Some(sort((name, descending))),
                    ..request(table(&server, "lines"), limit)
                };
                let all = read_all((&console, sorted)).await;
                assert_eq!(all, expected, "{name} {direction} by {limit}");
            }
        }
    }
}

/// The type of a key, and rows.
const KEYS: &[(&str, &str)] = &[
    (
        "bigint",
        "(1), (-9223372036854775808), (9223372036854775807)",
    ),
    ("decimal(20, 5)", "(1.00001), (1.00002), (-1)"),
    ("real", "(0.1), (0.2), (0.3)"),
    ("float", "(0.1), (0.30000000000000004), (0.3)"),
    ("money", "(0.0001), (0.0002), (-1)"),
    ("varchar(20)", "('a'), ('b'), ('it''s')"),
    (
        "varchar(20) collate Latin1_General_BIN",
        "('a'), ('A'), ('é')",
    ),
    ("char(5)", "('a'), ('ab'), ('b')"),
    ("nvarchar(20)", "(N'日'), (N'本'), (N'a')"),
    (
        "datetime",
        "('2024-01-01T00:00:00.003'), ('2024-01-01T00:00:00.007'), ('2024-01-01T00:00:00.010')",
    ),
    (
        "datetime2",
        "('2024-01-01T00:00:00.0000001'), ('2024-01-01T00:00:00.0000002'), ('0001-01-01')",
    ),
    (
        "smalldatetime",
        "('2024-01-01T00:01:00'), ('2024-01-01T00:02:00'), ('2024-01-01T00:03:00')",
    ),
    (
        "datetimeoffset",
        "('2024-01-01T00:00:00+10:00'), ('2024-01-01T00:00:00+09:00'), ('2024-01-01T00:00:00Z')",
    ),
    ("time", "('10:00'), ('10:00:00.0000001'), ('23:59')"),
    ("date", "('2024-01-01'), ('2024-01-02'), ('0001-01-01')"),
    (
        "uniqueidentifier",
        "('00000000-0000-0000-0000-0100000000ff'), ('ff000000-0000-0000-0000-000000000001'), ('00ff0000-0000-0000-0000-000000000002')",
    ),
    ("binary(4)", "(0x01), (0x02), (0xff)"),
    ("varbinary(9)", "(0x01), (0x010002), (0xff)"),
    ("bit", "(0), (1)"),
    ("hierarchyid", "('/1/'), ('/1/1/'), ('/2/')"),
];

async fn keys_of_every_type(server: Server) {
    let console = Console::open(&server).await;
    for (declared, values) in KEYS {
        console
            .setup(&format!(
                "drop table if exists cells; create table cells (cell {declared} primary key); insert cells values {values}"
            ))
            .await;
        for descending in [false, true] {
            let direction = if descending { "desc" } else { "" };
            let expected = console
                .rows(&format!("select * from cells order by cell {direction}"))
                .await;
            let sorted = BrowseRequest {
                sort: Some(sort(("cell", descending))),
                ..request(table(&server, "cells"), 1)
            };
            assert_eq!(
                read_all((&console, sorted)).await,
                expected,
                "{declared} {direction}"
            );
        }
    }
}

async fn without_a_key(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table heap (id int); insert heap values (1), (2), (3); create unique index a on heap (id);\ngo\ncreate view all_of_it as select * from heap")
        .await;
    let view = object((&server, ObjectKind::View), ["dbo", "all_of_it"]);
    for object in [table(&server, "heap"), view] {
        let first = request(object.clone(), 2);
        let page = console.session.browse(&first).await.unwrap();
        assert_eq!(page.order_at_first, None);
        let (page, next) = rows(page);
        assert_eq!(page.len(), 2);
        // It says that there is more, and why that cannot be shown.
        let second = BrowseRequest {
            after: next,
            ..first
        };
        assert!(second.after.is_some());
        let refused = console.session.browse(&second).await.err();
        assert!(
            matches!(refused, Some(EngineError::Unsupported(_))),
            "{refused:?}"
        );
    }
    let missing = console
        .session
        .browse(&request(table(&server, "nowhere"), 1))
        .await;
    assert!(missing.is_err());
}

async fn filters(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int primary key, status varchar(9)); create table customers (id int); insert orders values (1, 'open'), (2, 'closed'), (3, null)")
        .await;
    for (filter, count) in [
        ("status = 'open'", 1),
        ("status = 'open' or status is null", 2),
        ("id in (1, 2) -- both", 2),
        ("status like '%o%' /* a */", 2),
        (
            "not exists (select 1 from customers c where c.id = orders.id)",
            3,
        ),
        ("[status] = 'a' or (1 = 1)", 3),
        ("id = (select max(id) from orders)", 1),
    ] {
        let filtered = BrowseRequest {
            filter: Some(filter.to_owned()),
            ..request(table(&server, "orders"), 2)
        };
        assert_eq!(
            read_all((&console, filtered)).await.len(),
            count,
            "{filter}"
        );
    }
}

async fn what_a_filter_may_not_do(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int primary key); insert orders values (1);\ngo\ncreate function evil() returns int as begin exec xp_x; return 1 end")
        .await;
    for filter in [
        "1 = 1) delete orders where (1 = 1",
        "1 = 1; delete orders",
        "1 = 1 delete orders",
        "1 = 1) union all select 2 --",
        "1 = 1 order by 1",
        "1 = 1 exec sp_who",
        "dbo.evil() = 1",
        "id = @a",
        "id = 1 /*",
        "id = 'a",
        "(1 = 1",
        "",
        "next value for a = 1",
        "exists (select * from openrowset('a', 'b', 'c'))",
    ] {
        let filter = Some(filter.to_owned());
        let filtered = BrowseRequest {
            filter: filter.clone(),
            ..request(table(&server, "orders"), 2)
        };
        let refused = console.session.browse(&filtered).await;
        assert!(refused.is_err(), "{filter:?}");
        let object = table(&server, "orders");
        let refused = console
            .session
            .count(&CountRequest {
                object,
                filter: filter.clone(),
            })
            .await;
        assert!(refused.is_err(), "{filter:?}");
    }
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(1)
    );
}

/// Finds the row that has the cell, and with the opposite all others.
async fn a_filter_from_a_cell(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table cells (id int primary key, a real, b float, c decimal(9, 3), d varchar(9), e nvarchar(9),
                f datetime, g datetimeoffset, h varbinary(9), i uniqueidentifier, j bit, k xml, l money, m time, n text);
             insert cells values (1, 0.1, 0.1, 1.5, 'it''s', N'日', '2024-01-01T10:00:00.003', '2024-01-01T10:00:00.1234567+10:00',
                0x00ff, newid(), 1, '<a/>', 1.5, '10:00:00.0000001', 'a');
             insert cells (id) values (2)",
        )
        .await;
    let orders = table(&server, "cells");
    let row = console
        .rows("select * from cells where id = 1")
        .await
        .remove(0);
    let names = "abcdefghijklm".chars().map(String::from);
    for (name, value) in names.zip(&row[1..]) {
        for (test, id) in [
            (Test::Is(value.clone()), 1),
            (Test::IsNot(value.clone()), 2),
            (Test::Is(Value::Null), 2),
            (Test::IsNot(Value::Null), 1),
        ] {
            let filter = console.session.filter_source(&FilterRequest {
                within: Some("id < 9 or id = 10".to_owned()),
                conditions: vec![Condition {
                    path: vec![name.clone()],
                    test,
                }],
            });
            let filtered = BrowseRequest {
                filter: Some(filter.unwrap()),
                ..request(orders.clone(), 9)
            };
            let found = read_all((&console, filtered.clone())).await;
            let ids: Vec<_> = found.iter().map(|row| &row[0]).collect();
            assert_eq!(ids, [&Value::Int32(id)], "{:?}", filtered.filter);
        }
    }
}

async fn counts(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); insert orders values (1), (2), (null)")
        .await;
    for (filter, count) in [
        (None, 3),
        (Some("id > 1"), 1),
        (Some("id > 1 or id is null"), 2),
    ] {
        let request = CountRequest {
            object: table(&server, "orders"),
            filter: filter.map(str::to_owned),
        };
        assert_eq!(console.session.count(&request).await, Ok(count));
    }
}

async fn as_a_query(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create schema [a b];\ngo\ncreate table [a b].[c]]d] ([e f] int primary key); insert [a b].[c]]d] values (1), (2), (3)")
        .await;
    let request = BrowseRequest {
        filter: Some("[e f] > 1".to_owned()),
        sort: Some(sort(("e f", true))),
        ..request(object((&server, ObjectKind::Table), ["a b", "c]d"]), 5)
    };
    let (rows, _) = rows(console.session.browse(&request).await.unwrap());
    let source = console.session.browse_source(&request).unwrap();
    assert_eq!(console.rows(&source).await, rows);
    assert_eq!(rows, [[Value::Int32(3)], [Value::Int32(2)]]);
    assert_ne!(text(&source), text(""));
}
