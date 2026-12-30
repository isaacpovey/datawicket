use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    engine::{EditRequest, EngineError, Gate, Refusal},
    operation::{Operation, Risk},
    value::Value,
};
use tokio::time::timeout;

use super::{
    console::{Admits, AllowEverything, Console, object, table, text},
    on_each_version,
    server::Server,
};

on_each_version!(
    the_second_of_two_edits_conflicts,
    an_edit_waits_for_the_other_one,
    all_or_nothing,
    a_row_is_deleted_as_it_was_shown,
    values_that_are_only_nearly_equal,
    rows_without_a_key,
    triggers,
    a_trigger_that_comes_while_someone_decides,
    values_of_any_type,
    the_same_moment_elsewhere,
    values_the_column_refuses,
    names_that_need_quotes,
    the_gate_sees_what_the_user_saw,
);

const ORDERS: &str = "
    create table orders (id int primary key, status varchar(9), total decimal(12, 2));
    insert into orders values (1, 'open', 10), (2, 'open', 20), (3, 'open', 30)";

fn fields(fields: &[(&str, Value)]) -> Vec<(String, Value)> {
    let fields = fields.iter();
    fields
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

fn id(id: i32) -> Vec<(String, Value)> {
    fields(&[("id", Value::Int32(id))])
}

/// Changes a column of the row with this id.
fn update(
    (object, order): (ObjectRef, i32),
    (column, before, after): (&str, Value, Value),
) -> RowEdit {
    let change = RowChange::Update {
        key: id(order),
        fields: vec![FieldChange {
            path: vec![column.to_owned()],
            before,
            after,
        }],
    };
    RowEdit { object, change }
}

fn close((server, order): (&Server, i32)) -> RowEdit {
    update(
        (table(server, "orders"), order),
        ("status", text("open"), text("closed")),
    )
}

fn delete_open((server, order): (&Server, i32)) -> RowEdit {
    let row = [
        ("id", Value::Int32(order)),
        ("status", text("open")),
        ("total", Value::Decimal(format!("{order}0.00"))),
    ];
    RowEdit {
        object: table(server, "orders"),
        change: RowChange::Delete {
            key: id(order),
            before: fields(&row),
        },
    }
}

fn insert(object: ObjectRef, values: &[(&str, Value)]) -> RowEdit {
    let fields = fields(values);
    RowEdit {
        object,
        change: RowChange::Insert { fields },
    }
}

impl Console {
    async fn save(&self, edits: Vec<RowEdit>) -> Result<(), EngineError> {
        let gate = Arc::new(AllowEverything);
        self.session.apply_edits(EditRequest { edits, gate }).await
    }

    async fn statuses(&self) -> Vec<Value> {
        let rows = self.rows("select status from orders order by id").await;
        rows.into_iter().flatten().collect()
    }
}

fn conflict(edit: usize) -> Result<(), EngineError> {
    Err(EngineError::EditConflict { edit })
}

fn is_unsupported(result: &Result<(), EngineError>) -> bool {
    matches!(result, Err(EngineError::Unsupported(_)))
}

async fn the_second_of_two_edits_conflicts(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    assert_eq!(theirs.save(vec![close((&server, 1))]).await, Ok(()));
    assert_eq!(ours.save(vec![close((&server, 1))]).await, conflict(0));
    assert_eq!(
        ours.statuses().await,
        [text("closed"), text("open"), text("open")]
    );
    // Someone else's change to another column is not in the way.
    theirs
        .setup("update orders set total = 99 where id = 2")
        .await;
    assert_eq!(ours.save(vec![close((&server, 2))]).await, Ok(()));
    theirs.setup("delete from orders where id = 3").await;
    for edit in [close((&server, 3)), delete_open((&server, 3))] {
        assert_eq!(ours.save(vec![edit]).await, conflict(0));
    }
}

async fn an_edit_waits_for_the_other_one(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    let admin = Console::admin(&server).await;
    ours.setup(ORDERS).await;
    theirs
        .setup("begin tran; update orders set status = 'paid' where id = 1")
        .await;
    let waiting = ours.save(vec![close((&server, 1))]);
    let commit = async {
        let blocked = "select count(*) from sys.dm_exec_requests where blocking_session_id > 0 and database_id = db_id()";
        while admin.value(blocked).await == Value::Int32(0) {}
        theirs.setup("commit").await;
    };
    let both = async { tokio::join!(waiting, commit) };
    let (result, ()) = timeout(Duration::from_secs(20), both).await.unwrap();
    assert_eq!(result, conflict(0));
    assert_eq!(ours.statuses().await[0], text("paid"));
}

async fn all_or_nothing(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let orders = || table(&server, "orders");
    let new = insert(orders(), &[("id", Value::Int32(4))]);
    let taken = insert(orders(), &[("id", Value::Int32(2))]);
    let edits = vec![close((&server, 1)), delete_open((&server, 2)), new];
    let with_conflict = [edits.clone(), vec![close((&server, 9))]].concat();
    assert_eq!(console.save(with_conflict).await, conflict(3));
    let with_error = [vec![close((&server, 1))], vec![taken]].concat();
    let result = console.save(with_error).await;
    assert!(matches!(result, Err(EngineError::Query { code: Some(code), .. }) if code == "2627"));
    assert_eq!(
        console.statuses().await,
        [text("open"), text("open"), text("open")]
    );
    assert_eq!(console.save(edits).await, Ok(()));
    assert_eq!(
        console.statuses().await,
        [text("closed"), text("open"), Value::Null]
    );
}

async fn a_row_is_deleted_as_it_was_shown(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup("update orders set total = 21 where id = 2")
        .await;
    assert_eq!(
        console.save(vec![delete_open((&server, 2))]).await,
        conflict(0)
    );
    console.setup("alter table orders add note text").await;
    assert!(is_unsupported(
        &console.save(vec![delete_open((&server, 1))]).await
    ));
    console.setup("alter table orders drop column note").await;
    assert_eq!(console.save(vec![delete_open((&server, 1))]).await, Ok(()));
    assert_eq!(console.statuses().await.len(), 2);
}

/// The server's own `=` ignores case and spaces at the end.
async fn values_that_are_only_nearly_equal(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let orders = || (table(&server, "orders"), 1);
    for now in ["OPEN", "open ", "opén", "open' + char(0) + '"] {
        console
            .setup(&format!("update orders set status = '{now}' where id = 1"))
            .await;
        assert_eq!(
            console.save(vec![close((&server, 1))]).await,
            conflict(0),
            "{now}"
        );
    }
    console
        .setup("update orders set status = null where id = 1")
        .await;
    let was_null = update(orders(), ("status", Value::Null, text("a")));
    assert_eq!(console.save(vec![was_null.clone()]).await, Ok(()));
    assert_eq!(console.save(vec![was_null]).await, conflict(0));
}

async fn rows_without_a_key(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table heap (id int, status varchar(9)); insert heap values (1, 'open');\ngo\ncreate view all_of_it as select * from heap")
        .await;
    let change = || ("status", text("open"), text("a"));
    let heap = update((table(&server, "heap"), 1), change());
    assert!(is_unsupported(&console.save(vec![heap.clone()]).await));
    let view = object((&server, ObjectKind::View), ["dbo", "all_of_it"]);
    assert!(is_unsupported(
        &console.save(vec![update((view, 1), change())]).await
    ));
    // Any key will do.
    console.setup("create unique index a on heap (id)").await;
    assert_eq!(console.save(vec![heap]).await, Ok(()));
}

async fn triggers(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console.setup("create table audit (id int)").await;
    let after =
        |body: &str| format!("create or alter trigger watch on orders after update as {body}");
    // What it changes itself does not count.
    console
        .setup(&after("insert audit select 1 from sys.objects"))
        .await;
    assert_eq!(console.save(vec![close((&server, 1))]).await, Ok(()));
    console.setup(&after("rollback")).await;
    assert!(console.save(vec![close((&server, 2))]).await.is_err());
    console.setup("drop trigger watch").await;
    console
        .setup("create trigger watch on orders instead of update as return")
        .await;
    // The server counts the rows that the trigger was given, so this would look saved.
    assert!(is_unsupported(
        &console.save(vec![close((&server, 2))]).await
    ));
    assert_eq!(
        console.statuses().await,
        [text("closed"), text("open"), text("open")]
    );
}

/// Changes the server while the question is open.
struct Meanwhile {
    console: Console,
    source: &'static str,
}

#[async_trait]
impl Gate for Meanwhile {
    async fn admit(&self, _operation: &Operation) -> Result<(), Refusal> {
        self.console.setup(self.source).await;
        Ok(())
    }
}

async fn a_trigger_that_comes_while_someone_decides(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let new = insert(table(&server, "orders"), &[("id", Value::Int32(4))]);
    for (event, edit) in [
        ("update", close((&server, 1))),
        ("insert", new),
        ("delete", delete_open((&server, 2))),
    ] {
        let trigger = "create or alter trigger watch on orders instead of";
        console
            .setup(&format!(
                "{trigger} {event} as return;\ngo\ndisable trigger watch on orders"
            ))
            .await;
        let gate = Meanwhile {
            console: Console::open(&server).await,
            source: "enable trigger watch on orders",
        };
        let request = EditRequest {
            edits: vec![edit],
            gate: Arc::new(gate),
        };
        let saved = console.session.apply_edits(request).await;
        assert!(is_unsupported(&saved), "{event}: {saved:?}");
    }
}

async fn values_of_any_type(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table facts (id int primary key, fact sql_variant); insert facts values (1, null)")
        .await;
    let place = (table(&server, "facts"), 1);
    let change = update(place, ("fact", Value::Null, Value::Int32(1)));
    assert!(is_unsupported(&console.save(vec![change]).await));
}

/// The server's own `=` compares the moments.
async fn the_same_moment_elsewhere(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table visits (id int primary key, at datetimeoffset); insert visits values (1, '2026-01-02 10:00 +10:00')")
        .await;
    let read = console.value("select at from visits").await;
    let change = || {
        let place = (table(&server, "visits"), 1);
        update(place, ("at", read.clone(), Value::Null))
    };
    console
        .setup("update visits set at = '2026-01-02 00:00 +00:00'")
        .await;
    assert_eq!(console.save(vec![change()]).await, conflict(0));
    console
        .setup("update visits set at = '2026-01-02 10:00 +10:00'")
        .await;
    assert_eq!(console.save(vec![change()]).await, Ok(()));
}

async fn values_the_column_refuses(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let change =
        |column, before, after| update((table(&server, "orders"), 1), (column, before, after));
    let too_long = change("status", text("open"), text("much too long"));
    let result = console.save(vec![too_long]).await;
    assert!(
        matches!(result, Err(EngineError::Query { .. })),
        "{result:?}"
    );
    // The server would store question marks.
    let unknown_letters = change("status", text("open"), text("日本"));
    assert!(is_unsupported(&console.save(vec![unknown_letters]).await));
    let not_a_number = change("total", Value::Decimal("10.00".to_owned()), text("ten"));
    assert!(matches!(
        console.save(vec![not_a_number]).await,
        Err(EngineError::Query { .. })
    ));
    assert_eq!(console.save(vec![close((&server, 1))]).await, Ok(()));
}

async fn names_that_need_quotes(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table [a]] b] ([id] int primary key, [select] nvarchar(max)); insert [a]] b] values (1, 'open')").await;
    let long = "it's 日本 ".repeat(2_000);
    let place = || (table(&server, "a] b"), 1);
    let change = update(place(), ("select", text("open"), text(&long)));
    assert_eq!(console.save(vec![change]).await, Ok(()));
    assert_eq!(
        console.value("select [select] from [a]] b]").await,
        text(&long)
    );
    let back = update(place(), ("select", text(&long), Value::Null));
    assert_eq!(console.save(vec![back]).await, Ok(()));
}

async fn the_gate_sees_what_the_user_saw(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let edits = vec![close((&server, 1)), delete_open((&server, 2))];
    let planned = console.session.plan_edits(&edits).unwrap();
    let gate = Admits::first(1);
    let request = EditRequest {
        edits,
        gate: gate.clone(),
    };
    let refused = console.session.apply_edits(request).await;
    assert_eq!(refused, Err(Refusal::Denied.into()));
    let asked = gate.asked();
    for (asked, planned) in asked.iter().zip(&planned) {
        assert_eq!((&asked.source, asked.risk), (&planned.source, Risk::Change));
        assert_eq!(asked.objects, [table(&server, "orders")]);
    }
    assert_eq!(asked.len(), 2);
    // They mean the same when they are run as text.
    assert_eq!(console.statuses().await[0], text("open"));
    for planned in planned {
        assert_eq!(console.run(&planned.source).await.affected, [Some(1)]);
    }
}
