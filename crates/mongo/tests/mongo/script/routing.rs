//! MongoDB wire listeners expose which replica the driver actually chose.

use std::sync::{Arc, Mutex, OnceLock};

use datawicket_core::{
    connection::{HostPort, READ_PREFERENCE},
    engine::{Engine, RunEvent, Session},
};
use datawicket_mongo::MongoEngine;
use mongodb::bson::{Document, RawDocument, RawDocumentBuf, doc};

use super::{Allowing, request};
use crate::{
    hostile_server::{documents, hello, listening_as, name_of},
    support::{direct, request as connect, target},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Member {
    Primary,
    Secondary,
    AnotherSecondary,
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
                "secondary": role != Member::Primary,
                "logicalSessionTimeoutMinutes": 30,
                "setName": "activity",
                "hosts": hosts.get().unwrap().clone()
            });
            description
        };
        let session = Mutex::new(None);
        listening_as(greeting, move |command| {
            let name = name_of(command);
            if matches!(
                name,
                "find" | "insert" | "listDatabases" | "getMore" | "killCursors"
            ) {
                sent.lock().unwrap().push((role, name.to_owned()));
            }
            answer(command, &session)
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

const CURSOR: i64 = 1_i64 << 60;

fn answer(command: &RawDocument, session: &Mutex<Option<RawDocumentBuf>>) -> Document {
    match name_of(command) {
        "find" if command.get_str("find").ok() == Some("batches") => {
            let id = CURSOR + i64::from(command.get_document("filter").is_ok());
            *session.lock().unwrap() = Some(command.get_document("lsid").unwrap().to_owned());
            doc! {
                "ok": 1, "cursor": {
                    "id": id, "ns": "test.batches", "firstBatch": [{ "a": 1 }]
                }
            }
        }
        "getMore" => {
            assert_eq!(
                command.get_document("lsid").ok(),
                session.lock().unwrap().as_deref()
            );
            assert!(command.get("maxTimeMS").unwrap().is_none());
            doc! {
                "ok": 1, "cursor": {
                    "id": 0_i64, "ns": "test.batches", "nextBatch": [{ "a": 2 }]
                }
            }
        }
        "killCursors" => {
            let ids = command.get_array("cursors").unwrap();
            let first = ids.get(0).unwrap().unwrap().as_i64().unwrap();
            if let Some(second) = ids.get(1).unwrap() {
                doc! { "ok": 1, "cursorsNotFound": [first], "cursorsKilled": [second.as_i64().unwrap()] }
            } else {
                doc! { "ok": 1, "cursorsKilled": [first] }
            }
        }
        "insert" => doc! { "ok": 1, "n": 1 },
        "listDatabases" => doc! { "ok": 1, "databases": [] },
        _ => documents(vec![]),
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

#[tokio::test]
async fn cursor_batches_and_early_close_return_to_the_issuing_member() {
    use Member::{AnotherSecondary, Primary, Secondary};
    let servers = ReplicaSet::default();
    let session = servers
        .open("secondary", &[Primary, Secondary, AnotherSecondary])
        .await;
    let open = "const id = db.runCommand({ find: 'batches', batchSize: 1 }).cursor.id; db.runCommand({ ping: 1 });";
    let more = "const reply = db.runCommand({ getMore: id, collection: 'batches', batchSize: 1 });
                if (reply.cursor.nextBatch[0].a !== 2) throw new Error()";
    let close = "db.runCommand({ killCursors: 'batches', cursors: [id] })";
    for (source, expected) in [
        (
            "db.batches.find().batchSize(1).toArray()".to_owned(),
            "getMore",
        ),
        (format!("{open} {more}"), "getMore"),
        (format!("{open} {close}"), "killCursors"),
        (open.to_owned(), "killCursors"),
    ] {
        run(&*session, &source).await;
        let sent = std::mem::take(&mut *servers.sent.lock().unwrap());
        let issuer = sent[0].0;
        assert_ne!(issuer, Primary);
        assert_eq!(
            sent,
            [(issuer, "find".to_owned()), (issuer, expected.to_owned())],
            "{source}"
        );
    }
    session.close().await;
}

#[tokio::test]
async fn a_finished_cursor_does_not_change_where_a_live_cursor_closes() {
    use Member::{Primary, Secondary};
    let servers = ReplicaSet::default();
    let session = servers.open("secondary", &[Primary, Secondary]).await;
    let source = "
        const finished = db.runCommand({find: 'batches'}).cursor.id;
        db.runCommand({getMore: finished, collection: 'batches'});
        const live = db.runCommand({find: 'batches', filter: {a: 1}}).cursor.id;
        const reply = db.runCommand({killCursors: 'batches', cursors: [finished, live]});
        if (reply.cursorsKilled.length !== 1 || reply.cursorsNotFound.length !== 1) throw new Error()";
    run(&*session, source).await;
    assert_eq!(
        *servers.sent.lock().unwrap(),
        [
            (Secondary, "find".to_owned()),
            (Secondary, "getMore".to_owned()),
            (Secondary, "find".to_owned()),
            (Secondary, "killCursors".to_owned()),
        ]
    );
    session.close().await;
}

#[tokio::test]
async fn live_cursors_from_two_servers_cannot_be_closed_in_one_command() {
    use Member::{Primary, Secondary};
    let servers = ReplicaSet::default();
    let session = servers.open("secondary", &[Primary, Secondary]).await;
    let source = "
        const a = db.runCommand({find: 'batches'}).cursor.id;
        const b = db.runCommand({find: 'batches', filter: {$where: 'true'}}).cursor.id;
        let refused = false;
        try { db.runCommand({killCursors: 'batches', cursors: [a, b]}) }
        catch { refused = true }
        if (!refused) throw new Error()";
    run(&*session, source).await;
    let sent = std::mem::take(&mut *servers.sent.lock().unwrap());
    assert_eq!(
        sent[..2],
        [(Secondary, "find".to_owned()), (Primary, "find".to_owned())]
    );
    // Automatic cleanup still closes each cursor at its issuer.
    assert_eq!(sent.len(), 4);
    for role in [Primary, Secondary] {
        assert!(sent[2..].contains(&(role, "killCursors".to_owned())));
    }
    session.close().await;
}
