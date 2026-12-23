//! What may be opened as a page, going by the real labels.

use std::{num::NonZeroU32, time::Duration};

use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    catalog::{ObjectKind, ObjectRef},
    engine::Session,
};
use tokio::time::timeout;

use super::{
    browse::goes_further_than_a_read,
    shop::{Shop, object, table},
};
use crate::integration::{on_each_version, server::Server};

on_each_version!(plain_reads, more_than_reads);

/// Everything volatile here leaves a row in `ran`, or fails in a read-only transaction.
const SCHEMA: &str = "
create domain percentage as int check (value between 0 and 100);
create table discounts (id int primary key, amount percentage);
insert into discounts select i, i from generate_series(1, 30) as i;

create function doubled(int) returns int language plpgsql stable as $$ begin return $1 * 2; end $$;
create view doubles as select id, doubled(id) as twice from discounts;

create extension file_fdw;
create server files foreign data wrapper file_fdw;
create foreign table numbers (id int) server files options (program 'seq 1 30');

create table secrets (id int primary key, owner name);
insert into secrets select i, case when i <= 20 then 'clerk' else 'boss' end from generate_series(1, 30) as i;
alter table secrets enable row level security;
create policy own on secrets using (owner = current_user);
create role clerk login password 'correct horse/battery';
grant select on secrets to clerk;

create table ran (at timestamptz);
create function note(int) returns boolean language plpgsql volatile as
    $$ begin insert into ran values (now()); perform pg_sleep(600); return true; end $$;
create view noted as select id, note(id) from discounts;
create domain noted_number as int check (value is null or note(value));
create table readings (id int primary key, reading noted_number);
insert into readings values (1, null), (2, null);
create table watched (id int primary key);
insert into watched values (1);
alter table watched enable row level security;
create policy noting on watched using (note(id));
grant select on watched to clerk";

fn page(object: ObjectRef) -> BrowseRequest {
    BrowseRequest {
        object,
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(7).unwrap(),
    }
}

fn view(name: &str) -> ObjectRef {
    object(ObjectKind::View, "public", name)
}

/// The sizes of the pages.
async fn sizes(session: &dyn Session, object: ObjectRef) -> Vec<usize> {
    let mut request = page(object);
    let mut sizes = vec![];
    loop {
        let page = session.browse(&request).await.unwrap();
        let PageContent::Rows { rows, .. } = page.content else {
            panic!("Postgres has no documents");
        };
        sizes.push(rows.len());
        // Nothing tells the rows of a view or a foreign table apart.
        if page.next.as_ref().is_none_or(|key| key.0.is_empty()) {
            return sizes;
        }
        request.after = page.next;
    }
}

async fn plain_reads(server: Server) {
    let shop = Shop::empty(server).await;
    shop.admin.batch_execute(SCHEMA).await.unwrap();
    shop.admin
        .batch_execute("create table plain as select generate_series(1, 30) as id")
        .await
        .unwrap();
    let ours = &*shop.session;
    assert_eq!(sizes(ours, table("public", "plain")).await, [7, 7, 7, 7, 2]);
    let checked = table("public", "discounts");
    assert_eq!(sizes(ours, checked).await, [7, 7, 7, 7, 2]);
    assert_eq!(sizes(ours, view("doubles")).await, [7]);
    assert_eq!(sizes(ours, table("public", "numbers")).await, [7]);
    let clerk = shop.sign_in("clerk").await;
    let visible = sizes(&*clerk, table("public", "secrets")).await;
    assert_eq!(visible, [7, 7, 6]);
}

async fn more_than_reads(server: Server) {
    let shop = Shop::empty(server).await;
    shop.admin.batch_execute(SCHEMA).await.unwrap();
    let clerk = shop.sign_in("clerk").await;
    let filtered = BrowseRequest {
        filter: Some("note(id)".to_owned()),
        ..page(table("public", "discounts"))
    };
    for (session, request) in [
        (&shop.session, page(view("noted"))),
        (&shop.session, page(table("public", "readings"))),
        (&clerk, page(table("public", "watched"))),
        (&shop.session, filtered),
    ] {
        let soon = timeout(Duration::from_secs(5), session.browse(&request)).await;
        let refused = soon.unwrap();
        assert!(
            goes_further_than_a_read(&refused),
            "{:?}: {refused:?}",
            request.object
        );
        // The session goes on.
        let columns = session.describe(&request.object).await.unwrap().fields;
        assert!(!columns.is_empty());
    }
    let ran = shop.admin.query("select from ran", &[]).await.unwrap();
    assert!(ran.is_empty());
}
