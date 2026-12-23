use std::time::Duration;

use datawicket_core::engine::EngineError;
use mongodb::{Client, bson::doc};
use tokio::time::{sleep, timeout};

use super::{
    on_each_version,
    server::{Access, Server, connect},
};
use crate::support::{APPLICATION, direct, request, target};

on_each_version!(closing_leaves_nothing_behind);

async fn closing_leaves_nothing_behind(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let driver = server.driver().await;
    let connection = direct(target(vec![server.address().await]));
    let session = connect(request(connection)).await.unwrap();
    assert!(sockets(&driver).await > 0);

    session.close().await;
    assert_eq!(session.server().await, Err(EngineError::Lost));
    // The server takes a moment to notice a closed socket
    let gone = async {
        while sockets(&driver).await > 0 {
            sleep(Duration::from_millis(100)).await;
        }
    };
    timeout(Duration::from_secs(2), gone).await.unwrap();
    session.close().await;
}

/// How many connections the server has from this application.
async fn sockets(driver: &Client) -> usize {
    let pipeline = [
        doc! { "$currentOp": { "allUsers": true, "idleConnections": true } },
        doc! { "$match": { "appName": APPLICATION } },
    ];
    let mut found = driver.database("admin").aggregate(pipeline).await.unwrap();
    let mut count = 0;
    while found.advance().await.unwrap() {
        count += 1;
    }
    count
}
