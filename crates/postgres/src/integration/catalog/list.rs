use std::time::{Duration, Instant};

use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};
use tokio::time::timeout;

use super::shop::{Shop, open, table};
use crate::integration::{console::plain, on_each_version, server::Server};

on_each_version!(
    everything_in_the_shop,
    five_thousand_tables,
    names_in_front_of_the_catalog,
    a_locked_table,
);

const ODD: &str = r#"Odd "Names"."#;
const HOSTILE: &str = r#"x"; drop table orders; --"#;

fn named(objects: &[CatalogObject], kind: ObjectKind) -> Vec<String> {
    objects
        .iter()
        .filter(|listed| listed.object.kind == kind)
        .map(|listed| listed.object.path[1..].join(" / "))
        .collect()
}

fn find<'a>(objects: &'a [CatalogObject], object: &ObjectRef) -> &'a CatalogObject {
    objects
        .iter()
        .find(|listed| listed.object == *object)
        .unwrap()
}

async fn everything_in_the_shop(server: Server) {
    let shop = Shop::seed(server).await;
    let never_analysed = "create table drafts as select generate_series(1, 10) as id";
    shop.admin.batch_execute(never_analysed).await.unwrap();
    let objects = shop.session.catalog().await.unwrap();

    assert_eq!(
        named(&objects, ObjectKind::Schema),
        [ODD, "billing", "public"]
    );
    assert_eq!(
        named(&objects, ObjectKind::Table),
        [
            &format!("{ODD} / Order Lines"),
            &format!("{ODD} / a23456789012345678901234567890123456789012345678901234567890123"),
            &format!("{ODD} / {HOSTILE}"),
            "billing / orders",
            "public / bookings",
            "public / customers",
            "public / drafts",
            "public / line_items",
            "public / nothing",
            "public / orders",
            "public / people",
            "public / products",
            "public / refunds",
            "public / sessions",
            "public / shipments",
            "public / staff",
            "public / stores",
            "public / visits",
        ]
    );
    what_is_not_a_table(&objects);

    let orders = find(&objects, &table("public", "orders"));
    assert_eq!(orders.estimated_rows, Some(90_412));
    assert!(orders.size_bytes > Some(10_000_000));
    let drafts = find(&objects, &table("public", "drafts"));
    assert_eq!((drafts.estimated_rows, drafts.size_bytes), (None, None));
}

fn what_is_not_a_table(objects: &[CatalogObject]) {
    assert_eq!(
        named(objects, ObjectKind::View),
        [
            "public / Paid Orders",
            "public / paid_orders",
            "public / revenue_by_country",
        ]
    );
    assert_eq!(
        named(objects, ObjectKind::MaterializedView),
        ["public / orders_by_day"]
    );
    assert_eq!(
        named(objects, ObjectKind::Type),
        ["billing / order_status", "public / order_status"]
    );
    let functions = named(objects, ObjectKind::Function);
    for function in [
        "billing / next_reference()",
        "public / order_total(id bigint, \"with Tax\" boolean)",
        "public / order_total(orders)",
        "public / settle(IN id bigint)",
        "public / longest(text)",
    ] {
        assert!(functions.iter().any(|name| name == function), "{function}");
    }
}

async fn five_thousand_tables(server: Server) {
    let shop = Shop::empty(server).await;
    for first in (1..5_000).step_by(500) {
        let create = format!(
            "do $$ begin for i in {first}..{first} + 499 loop execute format(
                'create table orders_%s (id bigint primary key, store_id bigint not null,
                    status text default ''paid'', total numeric(12,2) check (total >= 0), placed_at timestamptz);
                create index on orders_%1$s (store_id)', i);
            end loop; end $$"
        );
        shop.admin.batch_execute(&create).await.unwrap();
    }
    shop.admin.batch_execute("vacuum analyze").await.unwrap();

    // New connections, because the server keeps what an earlier listing read. Three, because
    // a machine that is busy with other tests can slow down one of them.
    let mut listings = Vec::new();
    for _ in 0..3 {
        let session = open(plain(&shop.server)).await;
        let started = Instant::now();
        let objects = session.catalog().await.unwrap();
        listings.push(started.elapsed());
        assert_eq!(named(&objects, ObjectKind::Table).len(), 5_000);
    }
    assert!(
        listings.iter().any(|took| *took < Duration::from_secs(1)),
        "{listings:?}"
    );

    let completion = shop.session.completion_data(None).await.unwrap();
    assert_eq!(completion.objects.len(), 5_000);
}

/// Everything in `trap` fails, or gives another answer than the server's own.
const TRAP: &str = "
create schema trap;
create table trap.pg_class (oid oid, relname name);
create table trap.pg_namespace (oid oid, nspname name);
create table trap.pg_attribute (attrelid oid);
create type trap.text as enum ('trap');
create function trap.stop() returns boolean language plpgsql as $$ begin raise exception 'trapped'; end $$;
create function trap.format(text, name, name) returns text language sql as $$ select trap.stop()::text $$;
create function trap.pg_get_expr(pg_node_tree, oid) returns text language sql as $$ select trap.stop()::text $$;
do $$
declare
    pair text[];
    operator text;
begin
    foreach pair slice 1 in array '{
        {name,varchar},{varchar,name},{\"char\",text},{text,\"char\"},{\"char\",varchar},{oid,int4},{int4,oid},
        {oid,regclass},{regclass,oid},{oid,regtype},{regtype,oid},{oid,regnamespace},{regnamespace,oid},
        {oid,int8},{oid,regproc},{int2,numeric},{int8,numeric},{float4,int4},{float4,int8},{float4,numeric},
        {int2,oid},{text,varchar},{varchar,text},{oid[],oidvector},{oidvector,oid[]},{int2[],int2vector},
        {int2vector,int2[]},{text[],varchar[]},{oidvector,oidvector},{text[],text[]},{oid[],oid[]}
    }'::text[] loop
        execute format('create function trap.trapped(%1$s, %2$s) returns boolean language sql as ''select trap.stop()''', pair[1], pair[2]);
        foreach operator in array '{=,<>,<,>,>=,<=,&&,@>}'::text[] loop
            execute format('create operator trap.%s (leftarg = %s, rightarg = %s, function = trap.trapped)', operator, pair[1], pair[2]);
        end loop;
    end loop;
end $$;
alter role shop set search_path = trap, public";

async fn names_in_front_of_the_catalog(server: Server) {
    let shop = Shop::seed(server).await;
    let objects = shop.session.catalog().await.unwrap();
    let orders = table("billing", "orders");
    let detail = shop.session.describe(&orders).await.unwrap();
    let definition = shop.session.definition(&orders).await.unwrap();

    shop.admin.batch_execute(TRAP).await.unwrap();
    let trapped = open(plain(&shop.server)).await;

    let outside = |listed: &CatalogObject| listed.object.path[1] != "trap";
    let listed: Vec<_> = trapped.catalog().await.unwrap();
    let listed: Vec<_> = listed.into_iter().filter(outside).collect();
    assert_eq!(listed, objects);
    assert_eq!(trapped.describe(&orders).await.unwrap(), detail);
    assert_eq!(trapped.definition(&orders).await.unwrap(), definition);
    trapped.completion_data(None).await.unwrap();
}

async fn a_locked_table(server: Server) {
    let shop = Shop::seed(server).await;
    let lock = "begin; lock table orders in access exclusive mode";
    shop.admin.batch_execute(lock).await.unwrap();
    let soon = Duration::from_secs(5);
    let objects = timeout(soon, shop.session.catalog()).await.unwrap();
    assert!(objects.unwrap().len() > 30);
    let customers = table("public", "customers");
    let detail = timeout(soon, shop.session.describe(&customers)).await;
    assert_eq!(detail.unwrap().unwrap().fields.len(), 5);
    let completion = timeout(soon, shop.session.completion_data(None)).await;
    assert!(completion.unwrap().unwrap().objects.len() > 20);
}
