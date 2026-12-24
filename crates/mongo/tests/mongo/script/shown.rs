//! What somebody approves is the whole of what is sent.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use datawicket_core::{
    engine::{Gate, Refusal, RunEvent},
    operation::Operation,
};
use mongodb::bson::{Document, RawDocument, doc};

use super::{on_server, request};
use crate::hostile_server::name_of;

#[derive(Default)]
struct Allowing(Mutex<Vec<String>>);

#[async_trait]
impl Gate for Allowing {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.0.lock().unwrap().push(operation.source.clone());
        Ok(())
    }
}

/// The source of one operation in each place, and the documents that the server got.
struct Insert {
    approved: String,
    started: String,
    sent: Vec<Document>,
}

async fn insert(source: &str) -> Insert {
    let sent = Arc::new(Mutex::new(vec![]));
    let received = Arc::clone(&sent);
    let session = on_server(move |command: &RawDocument| {
        assert_eq!(name_of(command), "insert");
        let command = Document::try_from(command).unwrap();
        let documents = command.get_array("documents").unwrap().iter();
        let documents = documents.map(|document| document.as_document().unwrap().clone());
        received.lock().unwrap().extend(documents);
        doc! { "ok": 1, "n": 1 }
    });
    let gate = Arc::new(Allowing::default());
    let mut run = session.await.run(request(source, gate.clone())).await;
    let events = &mut run.as_mut().unwrap().events;
    let mut started = vec![];
    while let Some(event) = events.recv().await {
        if let RunEvent::Started { operation, .. } = event {
            started.push(operation.source);
        }
    }
    let approved = gate.0.lock().unwrap().pop().unwrap();
    let sent = std::mem::take(&mut *sent.lock().unwrap());
    Insert {
        approved,
        started: started.pop().unwrap(),
        sent,
    }
}

#[tokio::test]
async fn an_id_that_is_made_is_part_of_the_source() {
    for (source, documents) in [
        ("db.carts.insertOne({ a: 1 })", 1),
        ("db.carts.insertMany([{ a: 1 }, { a: 2 }])", 2),
        (
            "db.carts.bulkWrite([{ insertOne: { document: { a: 1 } } }])",
            1,
        ),
    ] {
        let Insert { approved, sent, .. } = insert(source).await;
        assert_eq!(sent.len(), documents, "{source}");
        for document in sent {
            let id = document.get_object_id("_id").unwrap();
            let shown = format!("{{ _id: ObjectId(\"{id}\"), a: ");
            assert!(approved.contains(&shown), "{approved}");
        }
    }
}

#[tokio::test]
async fn a_long_source_is_cut_only_after_it_is_approved() {
    let source = "db.carts.insertOne({ _id: 1, text: 'é'.repeat(100_000), last: 7 })";
    let Insert {
        approved, started, ..
    } = insert(source).await;
    let start = "db.getCollection(\"carts\").insertOne({ _id: 1, text: \"éé";
    assert!(approved.starts_with(start));
    assert!(approved.ends_with("é\", last: 7 })"));
    assert!(started.starts_with(start));
    assert!(started.len() < 70_000);
}
