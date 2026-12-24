use std::sync::Arc;

use datawicket_core::{
    engine::{
        Before, EngineError,
        Matched::{self, DependsOnEarlier, Estimate, Exact, Unknown},
        Preview, PreviewRequest, PreviewRow,
    },
    operation::Operation,
    value::Value,
};
use tokio_postgres::error::SqlState;

use super::{
    console::{Admits, AllowEverything, Console},
    on_each_version,
    server::Server,
};

on_each_version!(
    a_delete_changes_nothing,
    rows_before_and_after,
    new_rows,
    nothing_volatile_is_called,
    nothing_volatile_is_planned,
    everything_else_is_an_estimate,
    names_that_need_quotes,
    another_tab_may_mean_another_table,
    what_comes_after_a_change_is_not_counted,
);

const SCHEMA: &str = "
    create table customers (id int primary key, name varchar(5));
    create table orders (
        id serial primary key,
        customer_id int,
        status text not null default 'open',
        total numeric(12, 2)
    );
    insert into orders (customer_id, total) select 1, id from generate_series(1, 100) id;
    analyze orders";

impl Console {
    pub async fn with_orders(server: &Server) -> Self {
        let console = Self::open(server).await;
        console.setup(SCHEMA).await;
        console
    }

    pub async fn operation(&self, source: &str) -> Operation {
        let prepared = self.session.prepare(source).await.unwrap();
        prepared.operations.into_iter().next().unwrap()
    }

    pub async fn preview(&self, source: &str) -> Preview {
        let operation = self.operation(source).await;
        self.preview_of(operation).await.unwrap()
    }

    pub async fn preview_of(&self, operation: Operation) -> Result<Preview, EngineError> {
        let gate = Arc::new(AllowEverything);
        let request = PreviewRequest {
            operation,
            database: None,
            before: Before::OnlyReads,
            gate,
        };
        self.session.preview(request).await
    }

    pub async fn preview_through(
        &self,
        source: &str,
        gate: Arc<Admits>,
    ) -> Result<Preview, EngineError> {
        let operation = self.operation(source).await;
        let request = PreviewRequest {
            operation,
            database: None,
            before: Before::OnlyReads,
            gate,
        };
        self.session.preview(request).await
    }

    /// What each statement would change, as a console asks for it.
    async fn matched_in_turn(&self, source: &str) -> Vec<Matched> {
        let operations = self.session.prepare(source).await.unwrap().operations;
        let mut matched = vec![];
        for (index, operation) in operations.iter().enumerate() {
            let request = PreviewRequest {
                operation: operation.clone(),
                database: None,
                before: Before::of(&operations[..index]),
                gate: Arc::new(AllowEverything),
            };
            matched.push(self.session.preview(request).await.unwrap().matched);
        }
        matched
    }

    pub async fn matched(&self, source: &str) -> Matched {
        self.preview(source).await.matched
    }

    /// Everything in the table, and where its sequence is.
    async fn state(&self) -> Vec<Vec<Value>> {
        let state = "select o::text, s.last_value, s.is_called from orders o, orders_id_seq s";
        self.run(state).await.rows
    }
}

fn names(preview: &Preview) -> Vec<&str> {
    let columns = preview.columns.iter();
    columns.map(|column| column.name.as_str()).collect()
}

fn decimal(text: &str) -> Value {
    Value::Decimal(text.to_owned())
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn expression(text: &str) -> Value {
    Value::Tagged {
        type_name: "expression".to_owned(),
        text: text.to_owned(),
    }
}

async fn a_delete_changes_nothing(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create table log (id serial);
             create function on_delete() returns trigger language plpgsql as
             $$ begin insert into log default values; return old; end $$;
             create trigger log before delete on orders for each row execute function on_delete()",
        )
        .await;
    let before = console.state().await;

    let preview = console.preview("delete from orders where id <= 30").await;

    assert_eq!(preview.matched, Exact(30));
    assert_eq!(names(&preview), ["id", "customer_id", "status", "total"]);
    assert_eq!(preview.sample.len(), 20);
    assert_eq!(
        preview.sample[0],
        PreviewRow {
            before: vec![
                Value::Int32(1),
                Value::Int32(1),
                text("open"),
                decimal("1.00")
            ],
            after: None,
        }
    );
    assert_eq!(console.matched("delete from orders").await, Exact(100));

    // Not even when a function lies about being stable.
    console
        .setup(
            "create function advance() returns bigint language sql volatile as
             $$ select nextval('orders_id_seq') $$;
             create function lying(int) returns bigint language plpgsql stable as
             $$ begin return advance(); end $$",
        )
        .await;
    let operation = console
        .operation("delete from orders where lying(id) > 0")
        .await;
    let refused = console.preview_of(operation).await;
    assert!(
        matches!(refused, Err(EngineError::Query { code: Some(code), .. }) if code == SqlState::READ_ONLY_SQL_TRANSACTION.code())
    );
    assert_eq!(console.state().await, before);
    assert_eq!(
        console.value("select is_called from log_id_seq").await,
        Value::Bool(false)
    );
}

async fn rows_before_and_after(server: Server) {
    let console = Console::with_orders(&server).await;
    for (assignments, columns, after) in [
        (
            "total = total * 1.005, status = 'paid'",
            &["id", "total", "status"][..],
            vec![Value::Int32(7), decimal("7.04"), text("paid")],
        ),
        ("id = id + 1", &["id"], vec![Value::Int32(8)]),
        (
            "status = default, total = null",
            &["id", "status", "total"],
            vec![Value::Int32(7), expression("default"), Value::Null],
        ),
        (
            "(status, total) = ('paid', 3)",
            &["id", "status", "total"],
            vec![Value::Int32(7), text("paid"), decimal("3.00")],
        ),
        (
            "total = random()",
            &["id", "total"],
            vec![Value::Int32(7), expression("random()")],
        ),
        (
            "total = (select max(p.total) from orders p where p.id > o.id)",
            &["id", "total"],
            vec![Value::Int32(7), decimal("100.00")],
        ),
    ] {
        let source = format!("update orders o set {assignments} where o.id = 7");
        let preview = console.preview(&source).await;
        assert_eq!(preview.matched, Exact(1), "{source}");
        assert_eq!(names(&preview), columns, "{source}");
        assert_eq!(preview.sample[0].after, Some(after), "{source}");
        assert_eq!(preview.sample[0].before.len(), columns.len());
        assert_eq!(preview.sample[0].before[0], Value::Int32(7));
    }
    assert_eq!(
        console.value("select total from orders where id = 7").await,
        decimal("7.00")
    );
}

async fn new_rows(server: Server) {
    let console = Console::with_orders(&server).await;
    let preview = console
        .preview("insert into orders (total, status) values (1, 'paid'), (random(), default)")
        .await;
    assert_eq!(preview.matched, Exact(2));
    assert_eq!(names(&preview), ["total", "status"]);
    assert_eq!(preview.columns[0].types[0].name, "numeric");
    let after: Vec<_> = preview.sample.into_iter().map(|row| row.after).collect();
    assert_eq!(
        after,
        [
            Some(vec![decimal("1.00"), text("paid")]),
            Some(vec![expression("random()"), expression("default")]),
        ]
    );

    let preview = console
        .preview("insert into orders values (1, 2) on conflict do nothing")
        .await;
    assert_eq!(preview.matched, Estimate(1));
    assert_eq!(names(&preview), ["id", "customer_id"]);

    let many = "insert into customers (id) values ".to_owned() + &"(1),".repeat(2_000) + "(1)";
    let preview = console.preview(&many).await;
    assert_eq!(preview.matched, Exact(2_001));
    assert_eq!(preview.sample.len(), 20);
}

/// `nextval` would fail in a read-only transaction, so an error means it was called.
/// `setval` on a temporary sequence and `pg_notify` would work.
async fn nothing_volatile_is_called(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create function quietly(int) returns int language plpgsql volatile as
             $$ begin perform pg_sleep(60); return $1; end $$;
             create view slow_orders as select quietly(id) as id from orders",
        )
        .await;
    for (source, matched) in [
        (
            "update orders set total = nextval('orders_id_seq') where id = 1",
            Exact(1),
        ),
        (
            "update orders set total = quietly(1) where id = 1",
            Exact(1),
        ),
        (
            "insert into orders (total) values (nextval('orders_id_seq'))",
            Exact(1),
        ),
        ("insert into orders (total) values (quietly(1))", Exact(1)),
        (
            "insert into orders (total) values ((select max(id) from slow_orders))",
            Exact(1),
        ),
    ] {
        assert_eq!(console.matched(source).await, matched, "{source}");
    }
    for source in [
        "delete from orders where nextval('orders_id_seq') > 0",
        "delete from orders where random() < 0.5",
        "delete from orders where quietly(id) = 1",
        "update orders set total = 0 where id in (select id from slow_orders)",
        "insert into orders (total) select quietly(id) from orders",
    ] {
        assert!(
            matches!(console.matched(source).await, Estimate(_)),
            "{source}"
        );
    }
}

/// Not even an estimate is safe when the planner may call it.
async fn nothing_volatile_is_planned(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create function planned() returns bigint language sql immutable
             begin atomic select nextval('orders_id_seq'); end;
             create function quietly(int) returns int language plpgsql volatile as
             $$ begin perform pg_sleep(60); return $1; end $$;
             create domain checked as int check (quietly(value) > 0);
             create table lines (id int, amount checked)",
        )
        .await;
    for source in [
        "select planned()",
        "delete from orders where id = planned()",
        "insert into lines values (1, 1)",
        "insert into lines values (1, random())",
        "update lines set amount = 1",
    ] {
        assert_eq!(console.matched(source).await, Unknown, "{source}");
    }
}

async fn everything_else_is_an_estimate(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create rule redirect as on delete to customers do instead delete from orders;
             create view open_orders as select * from orders",
        )
        .await;
    for (source, matched) in [
        ("select * from orders", Estimate(100)),
        (
            "insert into orders (total) select total from orders",
            Estimate(100),
        ),
        (
            "with gone as (delete from orders returning id) insert into customers select id from gone",
            Estimate(200),
        ),
        ("update open_orders set total = 0", Estimate(100)),
        ("insert into orders default values", Estimate(1)),
        ("explain delete from orders", Unknown),
        ("truncate orders", Unknown),
        ("drop table orders", Unknown),
        ("do $$ begin delete from orders; end $$", Unknown),
        ("explain analyze delete from orders", Unknown),
        ("this is not sql", Unknown),
        ("delete from orders where no_such_function(id)", Unknown),
    ] {
        assert_eq!(console.matched(source).await, matched, "{source}");
    }
    assert!(matches!(
        console.matched("delete from customers where id = 1").await,
        Estimate(_)
    ));
    let joined = "update orders o set total = 0 from customers c where c.id = o.customer_id";
    assert!(matches!(console.matched(joined).await, Estimate(_)));
}

async fn names_that_need_quotes(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            r#"create schema "My Shop";
               create type "My Shop"."Order Status" as enum ('it''s "paid"', 'open');
               create table "My Shop"."drop table; --" (
                   "primary" int primary key, "it's" "My Shop"."Order Status", "été" text[]
               );
               insert into "My Shop"."drop table; --" values (1, 'open', '{}')"#,
        )
        .await;
    let preview = console
        .preview(
            r#"update "My Shop"."drop table; --" as "select"
               set "it's" = 'it''s "paid"', "été" = array['a;b', 'é']
               where "select"."primary" = 1 -- and nothing else"#,
        )
        .await;
    assert_eq!(preview.matched, Exact(1));
    assert_eq!(names(&preview), ["primary", "it's", "été"]);
    assert_eq!(
        preview.sample[0].after,
        Some(vec![
            Value::Int32(1),
            text("it's \"paid\""),
            Value::Array(vec![text("a;b"), text("é")]),
        ])
    );
}

async fn another_tab_may_mean_another_table(server: Server) {
    let console = Console::with_orders(&server).await;
    let source = "delete from orders where id = 1";
    let operation = console.operation(source).await;
    let preview = console.preview_of(operation.clone()).await.unwrap();
    assert_eq!(preview.matched, Exact(1));

    console
        .setup("create schema archive; create table archive.orders (id int); set search_path to archive")
        .await;
    let in_tab = console.label(source).await;
    assert_ne!(in_tab.objects, operation.objects);
    let preview = console.preview_of(in_tab).await.unwrap();
    assert_eq!(preview.matched, Unknown);
    assert_eq!(preview.sample, []);
}

/// Counted on its own, the delete would touch no row, or the wrong table.
async fn what_comes_after_a_change_is_not_counted(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create table flags (id int, on_ bool); insert into flags values (1, false);
             create schema archive; create table archive.orders (id int);
             create function quietly() returns int language sql volatile as 'select 1'",
        )
        .await;
    let delete = "delete from orders where exists (select 1 from flags where on_)";
    assert_eq!(console.matched(delete).await, Exact(0));
    for (first, matched) in [
        ("update flags set on_ = true where id = 1", Exact(1)),
        ("set search_path to archive", Unknown),
        ("select quietly()", Estimate(1)),
    ] {
        assert_eq!(
            console.matched_in_turn(&format!("{first}; {delete}")).await,
            [matched, DependsOnEarlier],
            "{first}"
        );
    }
    let after_reads = format!("select count(*) from flags; {delete}; select * from orders");
    assert_eq!(
        console.matched_in_turn(&after_reads).await,
        [Estimate(1), Exact(0), DependsOnEarlier]
    );
}
