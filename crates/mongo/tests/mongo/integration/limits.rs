use std::time::{Duration, Instant};

use datawicket_core::{
    browse::{BrowseRequest, CountRequest},
    catalog::ObjectKind,
    engine::EngineError,
    value::Value,
};
use mongodb::{Client, bson::doc};
use tokio::{
    join,
    time::{sleep, timeout},
};

use super::{
    browse::request,
    catalog::{collection, object},
    on_each_version,
    server::{Access, Server, connect, ready},
};
use crate::support::{self, APPLICATION, direct, target};

on_each_version!(
    calls_do_not_get_in_each_others_way,
    a_count_holds_up_nothing,
    a_slow_sample_makes_way_for_the_first_documents,
    a_refused_sample_makes_way_for_the_first_documents,
);

/// Takes the server minutes.
fn slow_page() -> BrowseRequest {
    let filter = "{ $expr: { $lt: [{ $reduce: {
        input: { $range: [0, 50000] }, initialValue: '$n', in: { $add: ['$$value', 1] },
    } }, 0] } }";
    BrowseRequest {
        filter: Some(filter.to_owned()),
        ..request("numbers", 10)
    }
}

/// How many commands of this application the server is working on.
async fn running(driver: &Client) -> usize {
    let pipeline = [
        doc! { "$currentOp": { "allUsers": true } },
        doc! { "$match": { "appName": APPLICATION, "command.aggregate": "numbers" } },
    ];
    let mut found = driver.database("admin").aggregate(pipeline).await.unwrap();
    let mut count = 0;
    while found.advance().await.unwrap() {
        count += 1;
    }
    count
}

async fn until(driver: &Client, count: usize) {
    let reached = async {
        while running(driver).await != count {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(10), reached).await.unwrap();
}

async fn calls_do_not_get_in_each_others_way(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script("db.numbers.insertMany(Array.from({ length: 20000 }, (_, n) => ({ n })))")
        .await;
    let driver = server.driver().await;
    let connection = direct(target(vec![server.address().await]));
    ready(connection.clone(), None).await;
    let session = connect(support::request(connection)).await.unwrap();

    let slow = slow_page();
    // More at once than the driver has connections
    let pages = async {
        let page = || session.browse(&slow);
        let stopped = timeout(Duration::from_secs(4), async {
            join!(page(), page(), page(), page(), page(), page())
        });
        assert!(stopped.await.is_err());
    };
    let others = async {
        until(&driver, 1).await;
        let started = Instant::now();
        session.catalog().await.unwrap();
        session.describe(&collection("numbers")).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(running(&driver).await, 1);
    };
    join!(pages, others);

    // Nobody waits for the page any more, so the server stops too, and the next one can go
    until(&driver, 0).await;
    let page = session.browse(&request("numbers", 10)).await.unwrap();
    assert!(page.next.is_some());

    let closing = async {
        until(&driver, 1).await;
        session.close().await;
    };
    let started = Instant::now();
    let (first, second, ()) = join!(session.browse(&slow), session.browse(&slow), closing);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(first.err(), Some(EngineError::Lost));
    assert_eq!(second.err(), Some(EngineError::Lost));
    assert_eq!(session.catalog().await, Err(EngineError::Lost));
}

async fn a_count_holds_up_nothing(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script("db.numbers.insertMany(Array.from({ length: 20000 }, (_, n) => ({ n })))")
        .await;
    let driver = server.driver().await;
    let connection = direct(target(vec![server.address().await]));
    ready(connection.clone(), None).await;
    let session = connect(support::request(connection)).await.unwrap();
    let counting = |filter| CountRequest {
        object: collection("numbers"),
        filter,
    };
    let slow = counting(slow_page().filter);
    let counts = timeout(Duration::from_secs(4), async {
        join!(session.count(&slow), session.count(&slow))
    });
    let others = async {
        until(&driver, 1).await;
        let started = Instant::now();
        session.browse(&request("numbers", 10)).await.unwrap();
        session.catalog().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(running(&driver).await, 1);
    };
    let (stopped, ()) = join!(counts, others);
    assert!(stopped.is_err());
    until(&driver, 0).await;
    assert_eq!(session.count(&counting(None)).await, Ok(20_000));
}

/// Random documents take this view about a minute, the first thousand a few seconds.
const SLOW_VIEW: &str = r#"
db.numbers.insertMany(Array.from({ length: 20000 }, (_, n) => ({ n })));
db.createView("slow", "numbers", [{ $set: {
  sum: { $reduce: { input: { $range: [0, 10000] }, initialValue: "$n", in: { $add: ["$$value", 1] } } },
} }, { $match: { sum: { $gt: -1 } } }]);
"#;

async fn a_slow_sample_makes_way_for_the_first_documents(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(SLOW_VIEW).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let started = Instant::now();
    let view = object(ObjectKind::View, ["activity", "slow"]);
    let slow = session.describe(&view).await.unwrap();
    assert!(started.elapsed() > Duration::from_secs(5));
    assert!(slow.sampled_documents > Some(0));
    assert_eq!(slow.fields[1].examples, [0, 1, 2, 3, 4].map(Value::Int32));
}

/// Not authorized, for every pipeline.
const REFUSED: &str = r#"
db.numbers.insertMany(Array.from({ length: 2000 }, (_, n) => ({ n })));
db.adminCommand({
  configureFailPoint: "failCommand", mode: "alwaysOn", data: { failCommands: ["aggregate"], errorCode: 13 },
});
"#;

async fn a_refused_sample_makes_way_for_the_first_documents(version: &str) {
    let server = Server::start(version, Access::FailPoints).await;
    server.script(REFUSED).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let refused = session.browse(&request("numbers", 10)).await;
    assert!(matches!(refused, Err(EngineError::Query { .. })));
    let numbers = session.describe(&collection("numbers")).await.unwrap();
    assert_eq!(numbers.sampled_documents, Some(1000));
    let expected = [0, 1, 2, 3, 4].map(Value::Int32);
    assert_eq!(numbers.fields[1].examples, expected);
}
