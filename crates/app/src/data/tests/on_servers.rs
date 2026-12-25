//! The same steps on real servers, from the keys to what is stored.

use std::{num::NonZeroU32, sync::Arc};

use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    edit::RowEdit,
    engine::{EditRequest, Session},
};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::ConsoleGate;
use tokio::runtime::Runtime;

use super::*;
use crate::{
    data::resolving::Resolution,
    test_world::{
        FakeDatabase,
        with_mongo::{self, session},
        with_postgres,
    },
};

const ORDERS: &str = "
    create type order_status as enum ('pending', 'paid', 'sent');
    create table customers (id int primary key, name text);
    create table orders (
        id bigint primary key,
        customer_id int references customers,
        status order_status not null default 'pending',
        note text
    );
    insert into customers values (1, 'Ada'), (2, 'Grace');
    insert into orders (id, customer_id)
        select id * 10, 1 + id % 2 from generate_series(1, 450) id;
    analyze orders;
";
const STORED: &str = "select concat_ws('|', id, status, coalesce(note, 'null')) from orders ";

fn postgres(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(with_postgres::Server::start(version));
    runtime.block_on(server.execute(ORDERS));
    let stored = |ids: &str| {
        let sql = format!("{STORED} where id in ({ids}) order by id");
        runtime.block_on(server.texts(&sql))
    };
    let engine = Arc::new(PostgresEngine::default());
    let fake = Arc::new(FakeDatabase::default());
    let world = World::with_engine(vec![server.connection()], (fake, engine));
    let mut it = open_ready(world, table("orders"), cx);

    // Rows that come in between are neither shown twice nor left out. The
    // newest is above the first page.
    runtime.block_on(server.execute("insert into orders (id) values (5), (2005), (9000)"));
    read_to_the_end(&mut it);
    let mut read: Vec<_> = (1..=450).map(|id| id * 10).chain([5, 2005]).collect();
    read.sort_unstable_by(|one, other| other.cmp(one));
    let read: Vec<_> = read.into_iter().map(Value::Int64).collect();
    assert_eq!(it.ids(), read);

    // Text, one of an enum, and null.
    it.type_in((0, &[3]), "it's \"mine\"");
    it.type_in((1, &[3]), "x");
    it.select(1, &[2]);
    it.press("enter");
    it.press("down enter");
    it.save();
    it.wait_until_saved();
    assert_eq!(
        stored("4490, 4500"),
        ["4490|paid|x", "4500|pending|it's \"mine\""]
    );
    it.act(|view, (window, cx)| view.filter.show("id >= 4480", (window, cx)));
    it.press("cmd-f enter");
    it.wait_until_read();
    it.select(2, &[3]);
    it.press("alt-backspace");
    it.save();
    it.wait_until_saved();
    assert_eq!(stored("4490"), ["4490|paid|null"]);
    assert_eq!(it.ids(), [9000, 4500, 4490, 4480].map(Value::Int64));

    changed_meanwhile(&mut it, |sql| runtime.block_on(server.execute(sql)));
    assert_eq!(stored("4480"), ["4480|sent|mine"]);

    no_longer_as_filtered(&mut it);
    assert_eq!(stored("4480"), ["4480|pending|mine"]);
}

fn read_to_the_end(it: &mut Opened<'_>) {
    while it.read(|view, _| view.shown.as_ref().unwrap().next != Next::End) {
        it.go_to_end();
        it.wait_until_read();
    }
}

fn no_longer_as_filtered(it: &mut Opened<'_>) {
    it.filter("status = 'sent'");
    it.wait_until_read();
    assert_eq!(it.ids(), [Value::Int64(4480)]);
    it.select(0, &[2]);
    it.press("enter");
    it.press("up up enter");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.ids(), []);
    assert!(it.read(|view, _| view.notice.is_some()));
}

fn changed_meanwhile(it: &mut Opened<'_>, execute: impl Fn(&str)) {
    it.type_in((3, &[3]), "mine");
    execute("update orders set status = 'sent', note = 'theirs' where id = 4480");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    let found = it.read(|view, _| view.conflict.clone().unwrap().found);
    let [clash] = found.clashes() else {
        panic!("only the note clashes");
    };
    assert_eq!(clash.now, Some(text("theirs")));
    it.act(|view, (window, cx)| view.resolve(Resolution::Mine, (window, cx)));
    it.save();
    it.wait_until_saved();
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn orders_are_read_and_changed_on_postgres_14(cx: &mut TestAppContext) {
    postgres("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn orders_are_read_and_changed_on_postgres_18(cx: &mut TestAppContext) {
    postgres("18", cx);
}

fn cart(id: i32, total: i32) -> Value {
    let named = |name: &str, value| (name.to_owned(), value);
    let price = Value::Document(vec![
        named("currency", text("EUR")),
        named("total", Value::Int32(total)),
    ]);
    Value::Document(vec![named("_id", Value::Int32(id)), named("price", price)])
}

async fn apply(session: &dyn Session, changes: Vec<RowChange>) {
    let edits = changes.into_iter().map(|change| RowEdit {
        object: carts(),
        change,
    });
    let gate = Arc::new(ConsoleGate::Writable);
    let edits = edits.collect();
    session
        .apply_edits(EditRequest { edits, gate })
        .await
        .unwrap();
}

/// The one with this id, as somebody else sees it.
async fn stored(session: &dyn Session, id: i32) -> Value {
    let request = BrowseRequest {
        object: carts(),
        filter: Some(format!("{{ _id: {id} }}")),
        sort: None,
        after: None,
        limit: NonZeroU32::MIN,
    };
    let page = session.browse(&request).await.unwrap();
    let PageContent::Documents(mut documents) = page.content else {
        panic!("it has documents");
    };
    documents.remove(0)
}

fn mongo(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(with_mongo::Server::launch(version));
    let engine = Arc::new(MongoEngine::default());
    let fake = Arc::new(FakeDatabase::default());
    let world = World::with_engine(vec![server.connection()], (fake, engine));
    let elsewhere = session(&world);
    let elsewhere = elsewhere.as_ref();
    let insert = |id| RowChange::Insert {
        fields: fields_of(cart(id, id)),
    };
    world.block_on(apply(elsewhere, (1..=250).map(insert).collect()));
    let mut it = open_ready(world, carts(), cx);

    it.world
        .block_on(apply(elsewhere, vec![insert(0), insert(251)]));
    read_to_the_end(&mut it);
    let expected: Vec<_> = (0..=250).rev().map(|id| vec![cart(id, id)]).collect();
    assert_eq!(it.rows(), expected);

    // The total in the price of the second one. The one that came is above.
    it.select(1, &[0, 1]);
    it.press("right");
    it.type_in((1, &[0, 1, 1]), "500");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.world.block_on(stored(elsewhere, 249)), cart(249, 500));

    // Read again, it starts with the one that came.
    assert_eq!(it.rows()[2], [cart(249, 500)]);
    total_changed_meanwhile(&mut it, elsewhere);
    assert_eq!(it.world.block_on(stored(elsewhere, 249)), cart(249, 260));

    replaced_as_text(&mut it);
    let fields = fields_of(it.world.block_on(stored(elsewhere, 249)));
    assert_eq!(fields[2], ("note".to_owned(), Value::Null));
}

fn fields_of(document: Value) -> Vec<(String, Value)> {
    let Value::Document(fields) = document else {
        panic!("it is a document");
    };
    fields
}

fn total_changed_meanwhile(it: &mut Opened<'_>, elsewhere: &dyn Session) {
    let total = RowChange::Update {
        key: vec![("_id".to_owned(), Value::Int32(249))],
        fields: vec![FieldChange {
            path: ["price", "total"].map(str::to_owned).to_vec(),
            before: Value::Int32(500),
            after: Value::Int32(300),
        }],
    };
    it.world.block_on(apply(elsewhere, vec![total]));
    it.select(2, &[0, 1]);
    it.press("right");
    it.type_in((2, &[0, 1, 1]), "260");
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.act(|view, (window, cx)| view.resolve(Resolution::Mine, (window, cx)));
    it.save();
    it.wait_until_saved();
}

fn replaced_as_text(it: &mut Opened<'_>) {
    it.filter("{ 'price.total': 260 }");
    it.wait_until_read();
    assert_eq!(it.rows(), [[cart(249, 260)]]);
    it.select(0, &[0]);
    it.act(|view, (window, cx)| view.edit_as_text((window, cx)));
    it.press("cmd-a");
    it.cx
        .simulate_input("{ _id: 249, price: { currency: 'EUR', total: 7 }, note: null }");
    it.press("cmd-enter");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.rows().len(), 0);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn carts_are_read_and_changed_on_mongo_6(cx: &mut TestAppContext) {
    mongo("6", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn carts_are_read_and_changed_on_mongo_8(cx: &mut TestAppContext) {
    mongo("8", cx);
}
