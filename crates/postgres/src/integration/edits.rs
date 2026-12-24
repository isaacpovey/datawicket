use std::{num::NonZeroU32, sync::Arc, time::Duration};

use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    engine::{EditRequest, EngineError, Gate, Refusal},
    operation::{Operation, Risk},
    value::Value,
};

use async_trait::async_trait;
use tokio::time::timeout;

use super::{
    console::{Admits, AllowEverything, Console},
    on_each_version,
    server::{Server, USER},
};

on_each_version!(
    the_second_of_two_edits_conflicts,
    an_edit_waits_for_the_other_one,
    all_or_nothing,
    nulls,
    a_row_is_deleted_as_it_was_shown,
    a_column_that_comes_while_deleting,
    another_table_of_the_same_name_while_deleting,
    a_dropped_change_is_a_conflict,
    rows_without_a_key,
    plans_that_nothing_would_run,
    keys_that_are_not_primary,
    names_and_values_that_need_quotes,
    a_long_value,
    the_gate_sees_what_the_user_saw,
    values_the_column_refuses,
);

pub const ORDERS: &str = "
    create table orders (id int primary key, status text, total numeric(12, 2));
    insert into orders values (1, 'open', 10), (2, 'open', 20), (3, 'open', 30)";

fn table(name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Table,
        path: [USER, "public", name].map(str::to_owned).to_vec(),
    }
}

pub fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn fields(fields: &[(&str, Value)]) -> Vec<(String, Value)> {
    let fields = fields.iter();
    fields
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

pub fn edit(name: &str, change: RowChange) -> RowEdit {
    RowEdit {
        object: table(name),
        change,
    }
}

pub fn id(id: i32) -> Vec<(String, Value)> {
    fields(&[("id", Value::Int32(id))])
}

pub fn field((column, before, after): (&str, Value, Value)) -> FieldChange {
    FieldChange {
        path: vec![column.to_owned()],
        before,
        after,
    }
}

/// Changes `orders.status` where it was `open`.
pub fn close(order: i32) -> RowEdit {
    let status = field(("status", text("open"), text("closed")));
    edit(
        "orders",
        RowChange::Update {
            key: id(order),
            fields: vec![status],
        },
    )
}

/// The key, and the whole row.
type Shown = (Vec<(String, Value)>, Vec<(String, Value)>);

pub fn delete(name: &str, (key, before): Shown) -> RowEdit {
    edit(name, RowChange::Delete { key, before })
}

/// A row of [`ORDERS`] as it is at first.
pub fn delete_open(order: i32) -> RowEdit {
    let row = fields(&[
        ("id", Value::Int32(order)),
        ("status", text("open")),
        ("total", Value::Decimal(format!("{order}0.00"))),
    ]);
    delete("orders", (id(order), row))
}

pub fn insert(name: &str, values: &[(&str, Value)]) -> RowEdit {
    let fields = fields(values);
    edit(name, RowChange::Insert { fields })
}

impl Console {
    pub async fn save(&self, edits: Vec<RowEdit>) -> Result<(), EngineError> {
        let gate = Arc::new(AllowEverything);
        self.session.apply_edits(EditRequest { edits, gate }).await
    }

    pub async fn rows(&self, source: &str) -> Vec<Vec<Value>> {
        let outcome = self.run(source).await;
        outcome.result.unwrap();
        outcome.rows
    }

    pub async fn statuses(&self) -> Vec<Value> {
        let rows = self.rows("select status from orders order by id").await;
        rows.into_iter().flatten().collect()
    }
}

pub fn conflict(edit: usize) -> Result<(), EngineError> {
    Err(EngineError::EditConflict { edit })
}

pub fn is_unsupported(result: &Result<(), EngineError>) -> bool {
    matches!(result, Err(EngineError::Unsupported(_)))
}

async fn the_second_of_two_edits_conflicts(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    assert_eq!(theirs.save(vec![close(1)]).await, Ok(()));
    let ship = field(("status", text("open"), text("shipped")));
    let ship = RowChange::Update {
        key: id(1),
        fields: vec![ship],
    };
    let result = ours.save(vec![edit("orders", ship)]).await;
    assert_eq!(result, conflict(0));
    assert_eq!(
        ours.statuses().await,
        [text("closed"), text("open"), text("open")]
    );

    // Someone else's change to another column is not in the way.
    theirs.setup("update orders set total = 99").await;
    assert_eq!(ours.save(vec![close(2)]).await, Ok(()));

    theirs.setup("delete from orders where id = 3").await;
    let result = ours.save(vec![close(3)]).await;
    assert_eq!(result, conflict(0));
    let result = ours.save(vec![delete_open(3)]).await;
    assert_eq!(result, conflict(0));
}

/// The first edit is not committed yet when the second one starts.
async fn an_edit_waits_for_the_other_one(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    // Would turn the conflict into a failure of the server.
    ours.setup(&format!(
        "alter database {USER} set default_transaction_isolation to 'serializable';
         alter database {USER} set default_transaction_read_only to on"
    ))
    .await;
    theirs
        .setup("begin read write; update orders set status = 'paid' where id = 1")
        .await;
    let waiting = ours.save(vec![close(1)]);
    let commit = async {
        let blocked = "select count(*) from pg_stat_activity where wait_event_type = 'Lock'";
        while ours.value(blocked).await == Value::Int64(0) {}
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
    let new = insert("orders", &[("id", Value::Int32(4))]);
    let taken = insert("orders", &[("id", Value::Int32(2))]);
    let edits = vec![close(1), delete_open(2), new.clone()];

    let with_conflict = [edits.clone(), vec![close(9)]].concat();
    let result = console.save(with_conflict).await;
    assert_eq!(result, conflict(3));
    let with_failure = [vec![close(1), new], vec![taken]].concat();
    let result = console.save(with_failure).await;
    assert!(matches!(result, Err(EngineError::Query { code: Some(code), .. }) if code == "23505"));
    assert_eq!(console.statuses().await, vec![text("open"); 3]);

    assert_eq!(console.save(edits).await, Ok(()));
    assert_eq!(
        console.statuses().await,
        [text("closed"), text("open"), Value::Null]
    );
}

async fn nulls(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int primary key, status text); insert into orders values (1)",
        )
        .await;
    let to = |before, after| {
        let fields = vec![field(("status", before, after))];
        vec![edit("orders", RowChange::Update { key: id(1), fields })]
    };
    let empty = console.save(to(text(""), text("a"))).await;
    assert_eq!(empty, conflict(0));
    let shown = console
        .session
        .plan_edits(&to(Value::Null, text("a")))
        .unwrap();
    let copied = format!("begin; {}; rollback", shown[0].source);
    assert_eq!(console.run(&copied).await.affected[1], Some(1));
    assert_eq!(console.save(to(Value::Null, text(""))).await, Ok(()));
    let null = console.save(to(Value::Null, text("a"))).await;
    assert_eq!(null, conflict(0));
    assert_eq!(console.save(to(text(""), Value::Null)).await, Ok(()));
    assert_eq!(console.statuses().await, [Value::Null]);
}

impl Console {
    /// The rows of the newest page, with the names of their columns.
    async fn shown(&self, name: &str) -> Vec<Vec<(String, Value)>> {
        let request = BrowseRequest {
            object: table(name),
            filter: None,
            sort: None,
            after: None,
            limit: NonZeroU32::new(10).unwrap(),
        };
        let page = self.session.browse(&request).await.unwrap();
        let PageContent::Rows { columns, rows } = page.content else {
            panic!("Postgres has no documents");
        };
        let named = |row: Vec<Value>| {
            let names = columns.iter().map(|column| column.name.clone());
            names.zip(row).collect()
        };
        rows.into_iter().map(named).collect()
    }
}

async fn a_row_is_deleted_as_it_was_shown(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table lamps (
                 id int primary key, code char(4), watts float8, meta json, place point,
                 \"Two words\" text, loud text generated always as (upper(\"Two words\")) stored
             );
             insert into lamps select i, 'a', 'NaN', '{\"a\":  1}', '(0.1,2)', null
             from generate_series(1, 4) as i",
        )
        .await;
    let rows = console.shown("lamps").await;
    let key = |row: &[(String, Value)]| row[..1].to_vec();
    let delete_row = |row: &Vec<(String, Value)>| delete("lamps", (key(row), row.clone()));

    // No column that this save is not about may be left out
    let partly = delete("lamps", (key(&rows[0]), rows[0][..6].to_vec()));
    assert!(is_unsupported(&console.save(vec![partly]).await));
    for change in [
        "code = 'b'",
        "watts = 1",
        "watts = null",
        "meta = '{\"a\": 1}'",
        "place = null",
        "\"Two words\" = ''",
    ] {
        console
            .setup(&format!("update lamps set {change} where id = 3"))
            .await;
        let edits = vec![delete_row(&rows[0]), delete_row(&rows[1])];
        assert_eq!(console.save(edits).await, conflict(1), "{change}");
        console
            .setup("delete from lamps where id = 3; insert into lamps select 3, code, watts, meta, place from lamps where id = 4")
            .await;
    }
    let planned = console.session.plan_edits(&[delete_row(&rows[0])]).unwrap();
    assert_eq!(console.run(&planned[0].source).await.affected, [Some(1)]);
    assert_eq!(console.save(vec![delete_row(&rows[1])]).await, Ok(()));

    console
        .setup("alter table lamps add column added int")
        .await;
    let result = console.save(vec![delete_row(&rows[2])]).await;
    assert!(is_unsupported(&result), "{result:?}");
    console.setup("alter table lamps drop column added").await;
    assert_eq!(console.save(vec![delete_row(&rows[2])]).await, Ok(()));
    // As text, in which NaN is equal to itself
    let left = format!("{:?}", console.shown("lamps").await);
    assert_eq!(left, format!("{:?}", &rows[3..]));
}

/// Someone changes the table while the delete waits for an answer.
struct Meanwhile {
    theirs: Console,
    change: &'static str,
}

#[async_trait]
impl Gate for Meanwhile {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        self.theirs.setup(self.change).await;
        Ok(())
    }
}

async fn a_column_that_comes_while_deleting(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    let gate = Arc::new(Meanwhile {
        theirs,
        change: "alter table orders add column is_gift bool default true",
    });
    let edits = vec![delete_open(1)];
    let refused = ours.session.apply_edits(EditRequest { edits, gate }).await;
    assert!(is_unsupported(&refused), "{refused:?}");
    assert_eq!(ours.statuses().await, vec![text("open"); 3]);
}

async fn another_table_of_the_same_name_while_deleting(server: Server) {
    let (ours, theirs) = (Console::open(&server).await, Console::open(&server).await);
    ours.setup(ORDERS).await;
    ours.setup("create schema newer; create table newer.orders as select * from orders")
        .await;
    ours.setup("alter table newer.orders add primary key (id)")
        .await;
    let gate = Arc::new(Meanwhile {
        theirs,
        change: "alter schema public rename to older; alter schema newer rename to public",
    });
    let edits = vec![delete_open(1)];
    let refused = ours.session.apply_edits(EditRequest { edits, gate }).await;
    assert!(is_unsupported(&refused), "{refused:?}");
    assert_eq!(ours.statuses().await, vec![text("open"); 3]);
}

async fn a_dropped_change_is_a_conflict(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup(
            "create function keep() returns trigger language plpgsql as 'begin return null; end';
             create trigger keep before insert or update or delete on orders
             for each row execute function keep()",
        )
        .await;
    let new = insert("orders", &[("id", Value::Int32(4))]);
    for edit in [close(1), delete_open(1), new] {
        let result = console.save(vec![edit]).await;
        assert_eq!(result, conflict(0));
    }
}

async fn rows_without_a_key(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    console
        .setup(
            "create view open_orders as select * from orders;
             create materialized view old_orders as select * from orders;
             create table lines (id int, name text); insert into lines values (1, 'a');
             create table codes (id int unique, name text); insert into codes values (null, 'a');
             create unique index on lines (id) where name = 'b';
             create unique index on lines ((id + 1))",
        )
        .await;
    let status = || fields(&[("status", text("open"))]);
    let id_and_status = || [id(1), status()].concat();
    let no_id = || fields(&[("id", Value::Null)]);
    let mut elsewhere = close(1);
    elsewhere.object.path[0] = "activity".to_owned();
    for edit in [
        delete("lines", (id(1), id(1))),
        delete("orders", (vec![], status())),
        delete("orders", (status(), status())),
        delete("orders", (id_and_status(), id_and_status())),
        delete("codes", (no_id(), no_id())),
        delete("open_orders", (id(1), id(1))),
        delete("old_orders", (id(1), id(1))),
        delete("missing", (id(1), id(1))),
        insert("open_orders", &[("id", Value::Int32(4))]),
        insert("orders", &[("missing", Value::Int32(4))]),
        elsewhere,
        edit(
            "orders",
            RowChange::Replace {
                key: id(1),
                before: id(1),
                after: id(1),
            },
        ),
    ] {
        let result = console.save(vec![edit.clone()]).await;
        assert!(is_unsupported(&result), "{edit:?} gave {result:?}");
    }
}

async fn plans_that_nothing_would_run(server: Server) {
    let console = Console::open(&server).await;
    let plan = |edit| console.session.plan_edits(&[edit]).map(drop);
    let mut without_key = close(1);
    if let RowChange::Update { key, .. } = &mut without_key.change {
        key.clear();
    }
    assert!(is_unsupported(&plan(without_key)));
    let status = || fields(&[("status", text("open"))]);
    let no_id = || fields(&[("id", Value::Null)]);
    for (key, before) in [
        (vec![], status()),
        (no_id(), no_id()),
        (id(1), vec![]),
        (id(1), status()),
        (id(1), id(2)),
        (id(1), [status(), id(2), id(1)].concat()),
    ] {
        let refused = plan(delete("orders", (key, before)));
        assert!(is_unsupported(&refused), "{refused:?}");
    }
}

async fn keys_that_are_not_primary(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table stock (shop int, code text, amount int, unique (shop, code));
             insert into stock values (1, 'a', 1), (1, 'b', 1), (2, 'a', 1);
             create table days (id int, day date, primary key (id, day)) partition by range (day);
             create table days_2024 partition of days for values from ('2024-01-01') to ('2025-01-01');
             insert into days values (1, '2024-05-01')",
        )
        .await;
    let key = fields(&[("code", text("a")), ("shop", Value::Int32(1))]);
    let amount = field(("amount", Value::Int32(1), Value::Int32(5)));
    let change = RowChange::Update {
        key,
        fields: vec![amount],
    };
    assert_eq!(console.save(vec![edit("stock", change)]).await, Ok(()));
    let sum = "select sum(amount)::int from stock";
    assert_eq!(console.value(sum).await, Value::Int32(7));

    let day = console.value("select day from days").await;
    let key = [id(1), fields(&[("day", day)])].concat();
    assert_eq!(
        console.save(vec![delete("days", (key.clone(), key))]).await,
        Ok(())
    );
    assert!(console.rows("select * from days").await.is_empty());
}

async fn names_and_values_that_need_quotes(server: Server) {
    let console = Console::open(&server).await;
    let odd = "a\"; drop table orders; --";
    let quoted = odd.replace('"', "\"\"");
    console
        .setup(&format!(
            "create table orders (id int);
             create table \"{quoted}\" (\"{quoted}\" text primary key, \"select\" text)"
        ))
        .await;
    let value = text("'; drop table orders; -- \\' $1");
    let row = insert(odd, &[(odd, value.clone()), ("select", value.clone())]);
    assert_eq!(console.save(vec![row]).await, Ok(()));
    let change = RowChange::Update {
        key: fields(&[(odd, value.clone())]),
        fields: vec![field(("select", value.clone(), text("\\")))],
    };
    let change = edit(odd, change);
    assert_eq!(console.save(vec![change.clone()]).await, Ok(()));
    let rows = console.rows(&format!("select * from \"{quoted}\"")).await;
    assert_eq!(rows, [[value, text("\\")]]);
    assert!(console.rows("select * from orders").await.is_empty());

    // The planned SQL is only shown, but must mean the same to someone who copies it.
    console
        .setup(&format!(
            "update \"{quoted}\" set \"select\" = '''; drop table orders; -- \\'' $1'"
        ))
        .await;
    let planned = console.session.plan_edits(&[change]).unwrap();
    assert_eq!(console.run(&planned[0].source).await.affected, [Some(1)]);
}

async fn a_long_value(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let status = text(&"/*".repeat(1024 * 1024));
    let change = RowChange::Update {
        key: id(1),
        fields: vec![field(("status", text("open"), status.clone()))],
    };
    let edits = vec![edit("orders", change)];
    assert!(console.session.plan_edits(&edits).is_ok());
    assert_eq!(console.save(edits).await, Ok(()));
    assert_eq!(console.statuses().await[0], status);
}

async fn the_gate_sees_what_the_user_saw(server: Server) {
    let console = Console::open(&server).await;
    console.setup(ORDERS).await;
    let edits = vec![close(1), delete_open(2)];
    let planned = console.session.plan_edits(&edits).unwrap();
    let gate = Admits::first(1);
    let request = EditRequest {
        edits,
        gate: gate.clone(),
    };
    let result = console.session.apply_edits(request).await;
    assert_eq!(result, Err(EngineError::Refused(Refusal::Denied)));
    assert_eq!(console.statuses().await, vec![text("open"); 3]);

    let asked = gate.asked();
    assert_eq!(asked.len(), 2);
    for (operation, planned) in asked.iter().zip(&planned) {
        let from_the_editor = console.label(&planned.source).await;
        assert_eq!(*operation, from_the_editor);
        assert_eq!(operation.risk, Risk::Change);
    }
}

async fn values_the_column_refuses(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (
                 id int generated always as identity primary key,
                 amount int,
                 name varchar(3) not null default 'new',
                 upper_name text generated always as (upper(name)) stored
             )",
        )
        .await;
    assert_eq!(console.save(vec![insert("orders", &[])]).await, Ok(()));
    let row = "select upper_name from orders where id = 1";
    assert_eq!(console.value(row).await, text("NEW"));
    for (column, value, code) in [
        ("name", text("long"), "22001"),
        ("name", Value::Null, "23502"),
        ("id", Value::Int32(7), "428C9"),
        ("amount", text("seven"), "22P02"),
        ("upper_name", text("A"), "428C9"),
    ] {
        let result = console
            .save(vec![insert("orders", &[(column, value)])])
            .await;
        let Err(EngineError::Query {
            code: Some(given), ..
        }) = result
        else {
            panic!("{column} gave {result:?}");
        };
        assert_eq!(given, code, "{column}");
    }
}
