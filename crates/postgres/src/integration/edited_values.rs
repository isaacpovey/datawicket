use std::slice::from_ref;

use datawicket_core::{edit::RowChange, value::Value};

use super::{
    console::Console,
    edits::{conflict, delete, edit, field, id, insert, text},
    on_each_version,
    server::Server,
};

on_each_version!(every_type_can_be_edited, old_values_are_compared_exactly);

/// The old and the new value of a column, as SQL literals.
pub const TYPES: &[(&str, &str, &str)] = &[
    ("bool", "true", "false"),
    ("int8", "9007199254740993", "9007199254740992"),
    ("real", "0.1", "1e-30"),
    ("real[]", "'{0.1,null}'", "'{1e-30}'"),
    ("float8", "0.1", "'-Infinity'"),
    ("numeric", "1.00", "1.000"),
    ("numeric(12, 2)", "1", "2.5"),
    ("char(4)", "'a'", "'b'"),
    ("varchar(3)", "'a'", "''"),
    ("citext", "'abc'", "'ABC'"),
    ("json", r#"'{"a": 1}'"#, r#"'{"a":1}'"#),
    ("jsonb", r#"'{"a": 1}'"#, "'null'"),
    ("xml", "'<a/>'", "'<b/>'"),
    ("bytea", r"'\x00ff'", r"'\x'"),
    ("uuid", "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'", "null"),
    ("date", "'2024-02-29'", "'infinity'"),
    ("time", "'23:59:59.5'", "'00:00'"),
    ("timestamp", "'2024-02-29 12:00'", "'0044-03-15 12:00 BC'"),
    ("timestamptz", "'2024-02-29 12:00+02'", "'1890-01-01'"),
    ("interval", "'1 mon -1 day 02:00'", "'1 day'"),
    ("text[]", r#"'{"a,b",NULL,"NULL","\"\\"}'"#, "'{}'"),
    ("int[]", "'{{1,2},{3,4}}'", "null"),
    ("box[]", "'{(1,1),(0,0);(3,3),(2,2)}'", "'{}'"),
    ("point", "'(1,2)'", "'(0.1,-3)'"),
    ("int4range", "'[1,5)'", "'empty'"),
    ("bit(3)", "'101'", "'000'"),
    ("money", "'12.50'", "'-1'"),
    ("inet", "'10.0.0.1/8'", "'::1'"),
    ("tsvector", "'a b'", "'c'"),
    ("\"Order state\"", "'open'", "'paid now'"),
    ("\"Order state\"[]", "'{open,\"paid now\"}'", "'{}'"),
    ("quantity", "1", "2"),
    ("price", "(1.50, 'EUR')", "(2, null)"),
];

async fn every_type_can_be_edited(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create extension citext;
             create type \"Order state\" as enum ('open', 'paid now');
             create domain quantity as int check (value > 0);
             create type price as (amount numeric, currency text)",
        )
        .await;
    for (declared, old, new) in TYPES {
        console
            .setup(&format!(
                "create table edited (id int primary key, value {declared});
                 insert into edited values (1, {old}), (2, {new})"
            ))
            .await;
        let read = "select value from edited order by id";
        let [before, after] = &console.rows(read).await.concat()[..] else {
            panic!("two rows");
        };
        let change = |fields| edit("edited", RowChange::Update { key: id(1), fields });
        let change = change(vec![field(("value", before.clone(), after.clone()))]);

        let planned = console.session.plan_edits(from_ref(&change)).unwrap();
        let copied = format!("begin; {}; rollback", planned[0].source);
        let affected = console.run(&copied).await.affected;
        assert_eq!(affected[1], Some(1), "{declared}");

        let saved = console.save(vec![change.clone()]).await;
        assert_eq!(saved, Ok(()), "{declared}");
        let same = "select a.value::text is not distinct from b.value::text
             from edited a, edited b where a.id = 1 and b.id = 2";
        assert_eq!(console.value(same).await, Value::Bool(true), "{declared}");
        let again = console.save(vec![change]).await;
        assert_eq!(again, conflict(0), "{declared}");

        let copy = [("id", Value::Int32(3)), ("value", before.clone())];
        assert_eq!(console.save(vec![insert("edited", &copy)]).await, Ok(()));
        let copied = "select value from edited where id = 3";
        assert_eq!(console.value(copied).await, *before, "{declared}");
        let shown = |value: &Value| {
            let row = [id(3), vec![("value".to_owned(), value.clone())]];
            delete("edited", (id(3), row.concat()))
        };
        let stale = console.save(vec![shown(after)]).await;
        assert_eq!(stale, conflict(0), "{declared}");
        assert_eq!(console.save(vec![shown(before)]).await, Ok(()));
        console.setup("drop table edited").await;
    }
}

/// `=` says these are equal, or does not exist.
async fn old_values_are_compared_exactly(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create extension citext;
             create collation loose (provider = icu, locale = 'und-u-ks-level2', deterministic = false)",
        )
        .await;
    for (declared, now, read) in [
        ("citext", "'ABC'", text("abc")),
        ("text collate loose", "'ABC'", text("abc")),
        ("numeric", "1.00", Value::Decimal("1.0".to_owned())),
        ("float8", "'-0'", Value::Double(0.0)),
        ("json", "'{\"a\":1}'", Value::Json("{\"a\": 1}".to_owned())),
    ] {
        console
            .setup(&format!(
                "create table edited (id int primary key, value {declared});
                 insert into edited values (1, {now})"
            ))
            .await;
        let fields = vec![field(("value", read, Value::Null))];
        let change = edit("edited", RowChange::Update { key: id(1), fields });
        let planned = console.session.plan_edits(from_ref(&change)).unwrap();
        let copied = console.run(&planned[0].source).await;
        assert_eq!(copied.affected, [Some(0)], "{declared}");
        let result = console.save(vec![change]).await;
        assert_eq!(result, conflict(0), "{declared}");
        console.setup("drop table edited").await;
    }
}
