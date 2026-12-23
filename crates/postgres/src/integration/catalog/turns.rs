use std::{num::NonZeroU32, sync::Arc, time::Duration};

use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::ObjectDetail,
    engine::{EngineError, Session},
};
use tokio::time::{sleep, timeout};

use super::shop::{NAP, Shop, table};
use crate::integration::{on_each_version, server::Server};

on_each_version!(
    the_catalog_does_not_wait_for_a_page,
    dropped_calls_stop,
    a_call_after_a_dropped_one,
    closing_stops_calls,
    closing_does_not_wait_for_a_call_nobody_polls,
);

const SOON: Duration = Duration::from_secs(5);

async fn page(session: &dyn Session, filter: &str) -> Result<Page, EngineError> {
    let request = BrowseRequest {
        object: table("public", "carts"),
        filter: Some(filter.to_owned()),
        sort: None,
        after: None,
        limit: NonZeroU32::MIN,
    };
    session.browse(&request).await
}

async fn describe(session: &dyn Session) -> Result<ObjectDetail, EngineError> {
    session.describe(&table("public", "carts")).await
}

enum Does {
    Sleep,
    Nothing,
}

impl Shop {
    async fn with_carts(server: Server) -> Self {
        let shop = Self::empty(server).await;
        let create = "create table carts as select 1 as id;
            alter table carts alter id set default 1";
        shop.admin.batch_execute(create).await.unwrap();
        shop.admin.batch_execute(NAP).await.unwrap();
        shop
    }

    async fn until_the_app(&self, does: Does) {
        let (condition, expected) = match does {
            Does::Sleep => ("wait_event = 'PgSleep'", 1),
            Does::Nothing => ("state = 'active'", 0),
        };
        let running = format!(
            "select count(*) from pg_stat_activity
                where application_name = 'DataWicket tests' and {condition}"
        );
        let reached = async {
            // Inside a transaction, the server would show the same state again.
            let look_again = "select pg_stat_clear_snapshot()";
            while self.count(&running).await != expected {
                self.admin.batch_execute(look_again).await.unwrap();
                sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(SOON, reached).await.unwrap();
    }

    async fn count(&self, sql: &str) -> i64 {
        self.admin.query_one(sql, &[]).await.unwrap().get(0)
    }
}

async fn the_catalog_does_not_wait_for_a_page(server: Server) {
    let shop = Shop::with_carts(server).await;
    let session = Arc::clone(&shop.session);
    let slow = tokio::spawn(async move { page(&*session, "nap(600) is null").await });
    shop.until_the_app(Does::Sleep).await;
    let objects = timeout(SOON, shop.session.catalog()).await.unwrap();
    assert_eq!(objects.unwrap().len(), 3);
    slow.abort();
}

async fn dropped_calls_stop(server: Server) {
    let shop = Shop::with_carts(server).await;
    let lock = "begin; lock table carts in access exclusive mode";
    shop.admin.batch_execute(lock).await.unwrap();
    let moment = Duration::from_millis(500);
    assert!(timeout(moment, describe(&*shop.session)).await.is_err());
    assert!(timeout(moment, page(&*shop.session, "true")).await.is_err());
    shop.until_the_app(Does::Nothing).await;
    shop.admin.batch_execute("rollback").await.unwrap();
    let described = timeout(SOON, describe(&*shop.session)).await.unwrap();
    assert_eq!(described.unwrap().fields.len(), 1);
    timeout(SOON, page(&*shop.session, "true"))
        .await
        .unwrap()
        .unwrap();
}

/// However far the call had come, its cancel does not reach the next one.
async fn a_call_after_a_dropped_one(server: Server) {
    let shop = Shop::with_carts(server).await;
    for dropped_after in (0..100).map(|step| Duration::from_micros(step * 200)) {
        let slow = page(&*shop.session, "nap(0.005) is not null");
        if let Ok(finished) = timeout(dropped_after, slow).await {
            finished.unwrap();
        }
        page(&*shop.session, "nap(0.005) is not null")
            .await
            .unwrap();
        let described = timeout(dropped_after, describe(&*shop.session)).await;
        if let Ok(finished) = described {
            finished.unwrap();
        }
        describe(&*shop.session).await.unwrap();
    }
}

async fn closing_stops_calls(server: Server) {
    let shop = Shop::with_carts(server).await;
    let session = Arc::clone(&shop.session);
    let slow = tokio::spawn(async move { page(&*session, "nap(600) is null").await });
    shop.until_the_app(Does::Sleep).await;
    timeout(SOON, shop.session.close()).await.unwrap();
    let stopped = timeout(SOON, slow).await.unwrap().unwrap();
    assert_eq!(stopped.err(), Some(EngineError::Lost));
    shop.until_the_app(Does::Nothing).await;
}

async fn closing_does_not_wait_for_a_call_nobody_polls(server: Server) {
    let shop = Shop::with_carts(server).await;
    let mut slow = Box::pin(page(&*shop.session, "nap(600) is null"));
    tokio::select! {
        biased;
        _ = &mut slow => panic!("the page should still be asleep"),
        () = shop.until_the_app(Does::Sleep) => {}
    }
    timeout(SOON, shop.session.close()).await.unwrap();
    let stopped = timeout(SOON, slow).await.unwrap();
    assert_eq!(stopped.err(), Some(EngineError::Lost));
    shop.until_the_app(Does::Nothing).await;
}
