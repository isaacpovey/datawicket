//! Two MongoDB wire listeners expose which replica the driver actually chose.

use std::sync::{Arc, Mutex, OnceLock};

use datawicket_core::{
    connection::{HostPort, READ_PREFERENCE},
    engine::{Engine, RunEvent, Session},
};
use datawicket_mongo::MongoEngine;
use mongodb::bson::doc;

use super::{Allowing, request};
use crate::{
    hostile_server::{documents, hello, listening_as, name_of},
    support::{direct, request as connect, target},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Member {
    Primary,
    Secondary,
}

#[derive(Default, Clone)]
struct ReplicaSet {
    hosts: Arc<OnceLock<Vec<String>>>,
    sent: Arc<Mutex<Vec<(Member, String)>>>,
}

impl ReplicaSet {
    async fn member(&self, role: Member) -> HostPort {
        let hosts = Arc::clone(&self.hosts);
        let sent = Arc::clone(&self.sent);
        let greeting = move || {
            let mut description = hello();
            description.extend(doc! {
                "isWritablePrimary": role == Member::Primary,
                "ismaster": role == Member::Primary,
                "secondary": role == Member::Secondary,
                "setName": "activity",
                "hosts": hosts.get().unwrap().clone()
            });
            description
        };
        listening_as(greeting, move |command| {
            let name = name_of(command);
            if matches!(name, "find" | "insert" | "listDatabases") {
                sent.lock().unwrap().push((role, name.to_owned()));
            }
            match name {
                "insert" => doc! { "ok": 1, "n": 1 },
                "listDatabases" => doc! { "ok": 1, "databases": [] },
                _ => documents(vec![]),
            }
        })
        .await
    }

    async fn open(&self, preference: &str, members: &[Member]) -> Arc<dyn Session> {
        let mut hosts = vec![];
        for member in members {
            hosts.push(self.member(*member).await);
        }
        self.hosts
            .set(
                hosts
                    .iter()
                    .map(|at| format!("{}:{}", at.host, at.port))
                    .collect(),
            )
            .unwrap();
        let mut settings = target(hosts);
        settings.options = vec![
            ("replicaSet".to_owned(), "activity".to_owned()),
            (READ_PREFERENCE.to_owned(), preference.to_owned()),
            ("serverSelectionTimeoutMS".to_owned(), "2000".to_owned()),
        ];
        MongoEngine::default()
            .connect(connect(direct(settings)))
            .await
            .unwrap()
    }
}

async fn run(session: &dyn Session, source: &str) {
    let request = request(source, Arc::new(Allowing::default()));
    let mut events = session.run(request).await.unwrap().events;
    while let Some(event) = events.recv().await {
        if let RunEvent::Finished(result) = event {
            result.unwrap();
            return;
        }
    }
    panic!("missing completion")
}

#[tokio::test]
async fn the_writer_override_applies_only_to_its_tab_and_writes_always_reach_the_primary() {
    use Member::{Primary, Secondary};
    let servers = ReplicaSet::default();
    let automatic = servers.open("secondary", &[Primary, Secondary]).await;
    let writer = automatic.writer().unwrap();
    automatic.catalog().await.unwrap();
    run(&*automatic, "db.carts.findOne(); db.carts.insertOne({a:1})").await;
    run(&*writer, "db.carts.findOne()").await;
    run(&*automatic, "db.carts.findOne()").await;
    assert_eq!(
        *servers.sent.lock().unwrap(),
        [
            (Secondary, "listDatabases".to_owned()),
            (Secondary, "find".to_owned()),
            (Primary, "insert".to_owned()),
            (Primary, "find".to_owned()),
            (Secondary, "find".to_owned()),
        ]
    );
    automatic.close().await;
    assert!(writer.catalog().await.is_err());
}

#[tokio::test]
async fn only_secondary_preferred_falls_back_to_a_lone_primary() {
    for preference in ["secondaryPreferred", "secondary"] {
        let servers = ReplicaSet::default();
        let session = servers.open(preference, &[Member::Primary]).await;
        let fallback = preference == "secondaryPreferred";
        assert_eq!(session.catalog().await.is_ok(), fallback);
        assert_eq!(servers.sent.lock().unwrap().len(), usize::from(fallback));
        session.close().await;
    }
}
