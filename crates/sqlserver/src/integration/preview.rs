use std::sync::Arc;

use datawicket_core::{
    engine::{Before, Matched, Preview, PreviewRequest},
    value::Value,
};

use super::{
    console::{Admits, AllowEverything, Console, text},
    on_each_version,
    server::Server,
};

on_each_version!(
    updates,
    filters_that_depend_on_more,
    deletes,
    inserts,
    counts_that_may_be_wrong,
    what_nobody_can_tell,
    in_time,
    nothing_changes,
);

const ORDERS: &str = "
    create table orders (id int primary key, status varchar(9) default 'new', total decimal(12, 2));
    insert into orders values (1, 'open', 10), (2, 'open', 20), (3, 'closed', 30)";

async fn preview((console, source): (&Console, &str)) -> Preview {
    let operation = console.prepare(source).await.operations.remove(0);
    let request = PreviewRequest {
        operation,
        database: None,
        before: Before::OnlyReads,
        gate: Arc::new(AllowEverything),
    };
    console.session.preview(request).await.unwrap()
}

fn decimal(text: &str) -> Value {
    Value::Decimal(text.to_owned())
}

fn expression(text: &str) -> Value {
    Value::Tagged {
        type_name: "expression".to_owned(),
        text: text.to_owned(),
    }
}

async fn updates(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let shown = preview((
        &console,
        "update orders set total = total * 2, STATUS = 'a' where status = 'open' -- both",
    ))
    .await;
    assert_eq!(shown.matched, Matched::Exact(2));
    let names: Vec<_> = shown.columns.iter().map(|column| &*column.name).collect();
    assert_eq!(names, ["id", "total", "status"]);
    let mut sample = shown.sample;
    sample.sort_by_key(|row| format!("{:?}", row.before[0]));
    assert_eq!(
        sample[1].before,
        [Value::Int32(2), decimal("20.00"), text("open")]
    );
    assert_eq!(
        sample[1].after,
        Some(vec![Value::Int32(2), decimal("40.00"), text("a")])
    );

    let shown = preview((
        &console,
        "update dbo.orders set status = default, total = rand() where getdate() > '2020-01-01'",
    ))
    .await;
    assert_eq!(shown.matched, Matched::WhenCounted(3));
    let after = shown.sample[0].after.as_ref().unwrap();
    assert_eq!(after[1..], [expression("default"), expression("rand()")]);
}

/// What the filter asks could have another answer once the change runs.
async fn filters_that_depend_on_more(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup("create function one() returns int as begin return datepart(year, getdate()) - 2000 end;\ngo\ncreate view now as select 1 id where getdate() > '2020-01-01'")
        .await;
    for (filter, expected) in [
        ("id = len('a')", Matched::Exact(1)),
        (
            "id in (select id from orders where total > 10)",
            Matched::Exact(2),
        ),
        ("coalesce(id, 1) = 1", Matched::Exact(1)),
        ("cast(total as decimal(9, 2)) > 10", Matched::Exact(2)),
        (
            "id in (select id from orders tablesample (100 percent))",
            Matched::WhenCounted(3),
        ),
        ("id < dbo.one()", Matched::WhenCounted(3)),
        ("id < [dbo].[one]()", Matched::WhenCounted(3)),
        ("id = isnull(scope_identity(), 1)", Matched::WhenCounted(1)),
        ("id in (select id from now)", Matched::WhenCounted(1)),
        (
            "id = 1 and exists (select 1 from [sys].dm_exec_sessions)",
            Matched::WhenCounted(1),
        ),
    ] {
        let source = format!("delete orders where {filter}");
        assert_eq!(
            preview((&console, &source)).await.matched,
            expected,
            "{filter}"
        );
    }
}

async fn deletes(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let shown = preview((&console, "delete from orders where id > 1")).await;
    assert_eq!(
        (shown.matched, shown.sample.len(), shown.columns.len()),
        (Matched::Exact(2), 2, 3)
    );
    assert!(shown.sample.iter().all(|row| row.after.is_none()));
    assert_eq!(
        preview((&console, "delete orders")).await.matched,
        Matched::Exact(3)
    );
    let none = preview((&console, "delete orders where id = 9")).await;
    assert_eq!((none.matched, none.sample), (Matched::Exact(0), vec![]));
}

async fn inserts(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let shown = preview((
        &console,
        "insert into orders (id, total, status) values (1 + 3, 5, default), (5, null, 'it''s')",
    ))
    .await;
    assert_eq!(shown.matched, Matched::Exact(2));
    let after: Vec<_> = shown
        .sample
        .into_iter()
        .map(|row| row.after.unwrap())
        .collect();
    assert_eq!(
        after[0],
        [Value::Int32(4), decimal("5.00"), expression("default")]
    );
    assert_eq!(after[1], [Value::Int32(5), Value::Null, text("it's")]);
    let shown = preview((&console, "insert orders values (7, 'a', 1)")).await;
    assert_eq!(shown.sample[0].after.as_ref().unwrap()[0], Value::Int32(7));
}

async fn counts_that_may_be_wrong(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup("create table seen (id int primary key with (ignore_dup_key = on))")
        .await;
    let twice = preview((&console, "insert seen values (1), (1)")).await;
    assert_eq!(twice.matched, Matched::Estimate(2));
    let delete = "delete orders where status = null";
    assert_eq!(preview((&console, delete)).await.matched, Matched::Exact(0));
    console.setup("set ansi_nulls off").await;
    assert_eq!(
        preview((&console, delete)).await.matched,
        Matched::Estimate(0)
    );
    console.session.close_tab(console.tab).await;
    assert_eq!(preview((&console, delete)).await.matched, Matched::Exact(0));
}

async fn what_nobody_can_tell(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup("create table watched (id int primary key); insert watched values (1);\ngo\ncreate trigger watch on watched instead of delete as return;\ngo\ncreate function evil() returns int as begin exec xp_x; return 1 end")
        .await;
    for source in [
        "update o set total = 1 from orders o join orders p on p.id = o.id",
        "delete watched where id = 1",
        "delete orders where id = dbo.evil()",
        "update orders set nothing = 1 where id = 1",
        "insert orders select * from orders",
        "insert orders (id) values (1, 2)",
        "truncate table orders",
        "select 1",
    ] {
        let shown = preview((&console, source)).await;
        assert_eq!(shown, Preview::without_rows(Matched::Unknown), "{source}");
    }
}

/// The table is locked, or takes long to count.
async fn in_time(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup("begin tran; update orders set total = 1")
        .await;
    let started = tokio::time::Instant::now();
    let shown = console.other_tab();
    let shown = preview((&shown, "delete orders where id = 1")).await;
    assert_eq!(shown.matched, Matched::Unknown);
    assert!(started.elapsed().as_secs() < 5);
}

async fn nothing_changes(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    // The first one also connects, which can take as long as a preview may on a busy machine.
    preview((&console, "delete orders where id = 1")).await;
    let operation = console
        .prepare("update orders set total = 0 where id = 1")
        .await
        .operations
        .remove(0);
    let gate = Admits::first(9);
    let request = |gate| PreviewRequest {
        operation: operation.clone(),
        database: None,
        before: Before::OnlyReads,
        gate,
    };
    console
        .session
        .preview(request(gate.clone()))
        .await
        .unwrap();
    let asked = gate.asked();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|asked| asked.is_plain_read()));
    assert!(
        console
            .session
            .preview(request(Admits::first(0)))
            .await
            .is_err()
    );
    let expected = decimal("10.00");
    assert_eq!(
        console.value("select total from orders where id = 1").await,
        expected
    );
}
