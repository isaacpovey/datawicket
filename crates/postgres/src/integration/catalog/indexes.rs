use std::time::Duration;

use datawicket_core::catalog::Enforces;
use tokio::time::{sleep, timeout};

use super::shop::{Shop, table};
use crate::integration::{
    on_each_version,
    server::{Server, USER},
};

on_each_version!(since_when_scans_are_counted, what_an_index_is_for);

/// Until somebody resets them, not every version has a date.
async fn since_when_scans_are_counted(server: Server) {
    let shop = Shop::seed(server).await;
    let reset = "select pg_stat_reset(), extract(epoch from now())::int8";
    let row = shop.admin.query_one(reset, &[]).await.unwrap();
    let reset_at: i64 = row.get(1);
    let is_told = async || {
        let indexes = shop.indexes(&table("public", "orders")).await;
        let scans = indexes[0].scans.unwrap();
        let since = scans.since?.unix_timestamp();
        (since - reset_at).abs().le(&5).then_some(())
    };
    // Older versions send statistics to a process of their own.
    let waiting = async {
        while is_told().await.is_none() {
            sleep(Duration::from_millis(100)).await;
        }
    };
    timeout(Duration::from_secs(30), waiting).await.unwrap();
}

const INDEXES: &str = r#"
    create table visitors (id int, name text, during tstzrange, exclude using gist (during with &&));
    create index "on public.visitors USING btree (x)" on visitors (name desc);
    insert into visitors (id) values (1), (1);
    create table parts (id int) partition by range (id);
    create unique index "odd ON ONLY public.parts USING hash" on parts (id);
    create index some_parts on parts (id) where id > 0;
"#;

async fn what_an_index_is_for(server: Server) {
    let shop = Shop::empty(server).await;
    shop.admin.batch_execute(INDEXES).await.unwrap();
    let never_done = "create unique index concurrently twice on visitors (id)";
    shop.admin.batch_execute(never_done).await.unwrap_err();
    let indexes = shop.indexes(&table("public", "visitors")).await;
    let found = indexes
        .iter()
        .map(|index| (&*index.summary, index.enforces, index.usable));
    assert_eq!(
        found.collect::<Vec<_>>(),
        [
            ("(name DESC)", None, true),
            ("(id)", Some(Enforces::UniqueValues), false),
            ("gist (during)", Some(Enforces::Exclusion), true),
        ]
    );
    let on_parts = shop.indexes(&table("public", "parts")).await;
    assert_eq!(on_parts[0].summary, "(id)");
    let partial = on_parts.iter().map(|index| index.partial);
    assert_eq!(partial.collect::<Vec<_>>(), [false, true]);

    // Then nothing says how often it was used
    assert!(indexes[0].scans.is_some());
    let stop_counting = "alter role all set track_counts = off";
    shop.admin.batch_execute(stop_counting).await.unwrap();
    let (_, session) = shop.open_database(USER).await;
    let detail = session.describe(&table("public", "visitors")).await;
    assert_eq!(detail.unwrap().indexes.unwrap()[0].scans, None);
}
