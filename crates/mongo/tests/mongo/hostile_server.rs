//! What a real server never answers.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use datawicket_core::{
    browse::{BrowseRequest, PageContent, PageKey, Sort},
    catalog::{ObjectKind, ObjectRef},
    connection::HostPort,
    edit::{RowChange, RowEdit},
    engine::{EditRequest, Engine, EngineError, Session},
    value::Value,
};
use datawicket_mongo::MongoEngine;
use mongodb::bson::{Bson, Document, RawDocument, RawDocumentBuf, doc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Result},
    net::{TcpListener, TcpStream},
};

use crate::{
    script::Allowing,
    support::{direct, host, request, target},
};

const REPLY: i32 = 1;
const QUERY: i32 = 2004;
const MESSAGE: i32 = 2013;
const MEGABYTE: usize = 1024 * 1024;

type Answers = Arc<dyn Fn(&RawDocument) -> Answer + Send + Sync>;

pub enum Answer {
    Reply(Document),
    /// The connection stays open.
    Silence,
    HangUp,
}

impl From<Document> for Answer {
    fn from(reply: Document) -> Self {
        Self::Reply(reply)
    }
}

/// Says it lets a message be 300 MB. Any other server lets it be 48 MB.
pub fn hello() -> Document {
    doc! {
        "ok": 1, "isWritablePrimary": true, "minWireVersion": 0, "maxWireVersion": 21,
        "maxBsonObjectSize": 100_000_000, "maxMessageSizeBytes": 300_000_000, "maxWriteBatchSize": 1000,
    }
}

pub fn documents(documents: Vec<Document>) -> Document {
    doc! { "ok": 1, "cursor": { "id": 0_i64, "ns": "activity.any", "firstBatch": documents } }
}

pub fn name_of(command: &RawDocument) -> &str {
    let first = command.iter().next().unwrap().unwrap();
    first.0.as_str()
}

fn answer(command: &RawDocument, answers: &Answers, greeting: &impl Fn() -> Document) -> Answer {
    match name_of(command) {
        // Only a save asks with a time limit.
        "hello" if command.get("maxTimeMS").unwrap().is_some() => answers(command),
        "hello" | "isMaster" | "ismaster" => greeting().into(),
        "buildInfo" => doc! { "ok": 1, "version": "7.0.0" }.into(),
        "connectionStatus" => doc! { "ok": 1, "authInfo": { "authenticatedUsers": [] } }.into(),
        _ => answers(command),
    }
}

async fn serve(mut client: TcpStream, answers: Answers) -> Result<()> {
    loop {
        let length = client.read_i32_le().await?;
        let id = client.read_i32_le().await?;
        client.read_i32_le().await?;
        let kind = client.read_i32_le().await?;
        let mut message = vec![0; usize::try_from(length).unwrap() - 16];
        client.read_exact(&mut message).await?;
        let start = match kind {
            // The flags, `admin.$cmd` and two numbers, or the flags and the kind of section
            QUERY => 4 + "admin.$cmd\0".len() + 8,
            _ => 5,
        };
        let size = i32::from_le_bytes(message[start..start + 4].try_into().unwrap());
        let command = &message[start..start + usize::try_from(size).unwrap()];
        let answer = match answers(RawDocument::from_bytes(command).unwrap()) {
            Answer::Reply(answer) => answer,
            Answer::Silence => continue,
            Answer::HangUp => return Ok(()),
        };
        let answer = RawDocumentBuf::try_from(&answer).unwrap().into_bytes();
        let (kind, before) = match kind {
            QUERY => (REPLY, [&[0; 16][..], &1_i32.to_le_bytes()].concat()),
            _ => (MESSAGE, vec![0; 5]),
        };
        let length = i32::try_from(16 + before.len() + answer.len()).unwrap();
        let header = [length, 0, id, kind].map(i32::to_le_bytes).concat();
        client.write_all(&[header, before, answer].concat()).await?;
    }
}

pub async fn listening<A: Into<Answer>>(
    answers: impl Fn(&RawDocument) -> A + Send + Sync + 'static,
) -> HostPort {
    listening_as(hello, answers).await
}

pub async fn listening_as<A: Into<Answer>>(
    greeting: impl Fn() -> Document + Send + Sync + 'static,
    answers: impl Fn(&RawDocument) -> A + Send + Sync + 'static,
) -> HostPort {
    let commands: Answers = Arc::new(move |command| answers(command).into());
    let answers: Answers = Arc::new(move |command| answer(command, &commands, &greeting));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(serve(client, Arc::clone(&answers)));
        }
    });
    host("127.0.0.1", port)
}

async fn connected<A: Into<Answer>>(
    answers: impl Fn(&RawDocument) -> A + Send + Sync + 'static,
) -> Arc<dyn Session> {
    let connection = direct(target(vec![listening(answers).await]));
    let engine = MongoEngine::default();
    engine.connect(request(connection)).await.unwrap()
}

fn listed(name: &str) -> Document {
    doc! { "name": name, "type": "collection", "options": {} }
}

/// A server with one database that has these collections.
async fn with_names(database: String, collections: Vec<String>) -> Arc<dyn Session> {
    connected(move |command| match name_of(command) {
        "listDatabases" => doc! { "ok": 1, "databases": [{ "name": &database }] },
        "listCollections" => documents(collections.iter().map(|name| listed(name)).collect()),
        "count" => doc! { "ok": 1, "n": 1 },
        _ => documents(vec![]),
    })
    .await
}

fn view(name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::View,
        path: vec!["activity".to_owned(), name.to_owned()],
    }
}

fn page_of(name: &str) -> BrowseRequest {
    BrowseRequest {
        object: view(name),
        filter: None,
        sort: None,
        after: None,
        limit: 1.try_into().unwrap(),
    }
}

#[tokio::test]
async fn names_that_are_too_long_are_refused() {
    let names = |database: usize, collection: usize| {
        with_names("d".repeat(database), vec!["c".repeat(collection)])
    };
    assert_eq!(names(64, 190).await.catalog().await.unwrap().len(), 2);
    for (database, collection) in [(65, 1), (MEGABYTE, 1), (64, 191), (8, MEGABYTE)] {
        let refused = names(database, collection).await.catalog().await;
        assert!(matches!(refused, Err(EngineError::Driver(_))));
    }
}

/// Together they are only 10 MB, but each takes more than that to keep.
#[tokio::test]
async fn too_many_short_names_are_refused() {
    let names = (0..300_000).map(|name| name.to_string()).collect();
    let session = with_names("activity".to_owned(), names).await;
    let refused = session.catalog().await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
}

#[tokio::test]
async fn a_document_that_is_too_large_is_refused() {
    let session = async |validator: usize, index: usize| {
        connected(move |command| match name_of(command) {
            "listCollections" => {
                let options = doc! { "validator": { "a": "x".repeat(validator) } };
                let carts = doc! { "name": "carts", "type": "collection", "options": options };
                documents(vec![carts])
            }
            "listIndexes" => {
                let key = doc! { "a": 1 };
                documents(vec![
                    doc! { "name": "a", "key": key, "more": "x".repeat(index) },
                ])
            }
            _ => documents(vec![]),
        })
        .await
    };
    let carts = ObjectRef {
        kind: ObjectKind::Collection,
        ..view("carts")
    };
    let detail = session(15 * MEGABYTE, 1).await.describe(&carts).await;
    assert_eq!(detail.unwrap().constraints.len(), 1);
    for (validator, index) in [(17 * MEGABYTE, 1), (1, 17 * MEGABYTE)] {
        let refused = session(validator, index).await.describe(&carts).await;
        assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    }
}

#[tokio::test]
async fn an_answer_that_is_too_large_is_refused() {
    let more = "x".repeat(17 * MEGABYTE);
    let session = connected(move |_| doc! { "ok": 1, "databases": [], "more": &more }).await;
    let refused = session.catalog().await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
}

#[tokio::test]
async fn a_view_that_takes_long_to_check_is_not_read() {
    let session = connected(|command| match name_of(command) {
        "listCollections" => {
            let pipeline = [doc! { "$match": { "a": "x".repeat(2 * MEGABYTE) } }];
            let options = doc! { "viewOn": "carts", "pipeline": pipeline.to_vec() };
            documents(vec![
                doc! { "name": "v", "type": "view", "options": options },
            ])
        }
        name => panic!("sent {name}"),
    })
    .await;
    let refused = session.browse(&page_of("v")).await;
    assert!(matches!(refused, Err(EngineError::Refused(_))));
}

/// Every collection that is asked for is a view of one more.
#[tokio::test]
async fn views_without_an_end_are_not_read() {
    let asked = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&asked);
    let session = connected(move |command| match name_of(command) {
        "listCollections" => {
            let next = count.fetch_add(1, Ordering::Relaxed);
            let options = doc! { "viewOn": format!("v{next}"), "pipeline": Bson::Array(vec![]) };
            documents(vec![
                doc! { "name": "v", "type": "view", "options": options },
            ])
        }
        name => panic!("sent {name}"),
    })
    .await;
    let refused = session.browse(&page_of("v")).await;
    assert!(matches!(refused, Err(EngineError::Refused(_))));
    assert!(asked.load(Ordering::Relaxed) < 30);
}

/// Before the first edit is sent, a lost connection leaves nothing open.
#[tokio::test]
async fn a_save_is_only_lost_once_an_edit_was_sent() {
    let save = async |cut_off: &'static str| {
        let session = connected(move |command| match name_of(command) {
            name if name == cut_off => Answer::HangUp,
            "hello" => hello().into(),
            name => panic!("sent {name}"),
        })
        .await;
        let edits = vec![RowEdit {
            object: ObjectRef {
                kind: ObjectKind::Collection,
                ..view("carts")
            },
            change: RowChange::Insert {
                fields: vec![("_id".to_owned(), Value::Int32(1))],
            },
        }];
        let gate = Arc::new(Allowing::default());
        session.apply_edits(EditRequest { edits, gate }).await
    };
    assert_eq!(save("insert").await, Err(EngineError::Lost));
    let before = save("hello").await;
    assert!(matches!(before, Err(EngineError::Unreachable { .. })));
}

/// The first page of `carts` by `n`, which the server says has an index.
fn page_by_n() -> BrowseRequest {
    let sort = Sort {
        path: vec!["n".to_owned()],
        descending: false,
    };
    BrowseRequest {
        object: ObjectRef {
            kind: ObjectKind::Collection,
            ..view("carts")
        },
        sort: Some(sort),
        ..page_of("carts")
    }
}

fn plan_with_index() -> Document {
    let scan = doc! { "stage": "IXSCAN", "multiKeyPaths": { "n": [] } };
    doc! { "ok": 1, "queryPlanner": { "winningPlan": scan } }
}

fn key(n: i32) -> Document {
    doc! { "value": n, "id": n }
}

/// A page with 1, where another one follows. The last command of the index finds no more than
/// that, as when somebody deletes the document at the edge right before it.
async fn page_with_edge(edge: Document) -> (Vec<Value>, u32) {
    let asked = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&asked);
    let found = |n: i32| [doc! { "_id": n }, key(n)];
    let session = connected(move |command| {
        let sent = Document::try_from(command).unwrap().to_string();
        match name_of(command) {
            "listCollections" => documents(vec![listed("carts")]),
            "explain" => plan_with_index(),
            "getMore" => panic!("asked for more than the edge"),
            _ if sent.contains("$unionWith") => {
                count.fetch_add(1, Ordering::Relaxed);
                documents(found(1).to_vec())
            }
            _ if sent.contains("$skip") => edge.clone(),
            _ => documents([found(1), found(3)].concat()),
        }
    })
    .await;
    let page = session.browse(&page_by_n()).await.unwrap();
    assert!(page.next.is_some());
    let PageContent::Documents(documents) = page.content else {
        panic!("not documents");
    };
    (documents, asked.load(Ordering::Relaxed))
}

fn edge(value: Bson) -> Document {
    documents(vec![doc! { "edge": value }])
}

fn only_the_first() -> Vec<Value> {
    vec![Value::Document(vec![("_id".to_owned(), Value::Int32(1))])]
}

#[tokio::test]
async fn a_document_that_goes_before_the_page_is_read_does_not_end_it() {
    let page = page_with_edge(edge(Bson::Int32(2))).await;
    assert_eq!(page, (only_the_first(), 1));
}

#[tokio::test]
async fn an_edge_that_no_index_can_be_asked_for_leads_to_a_full_sort() {
    for value in [
        Bson::Undefined,
        Bson::Array(vec![]),
        Bson::String("x".repeat(2 * MEGABYTE)),
    ] {
        let page = page_with_edge(edge(value)).await;
        assert_eq!(page, (only_the_first(), 0));
    }
}

#[tokio::test]
async fn nothing_after_the_edge_is_read() {
    for (value, asked) in [(Bson::Int32(2), 1), (Bson::Undefined, 0)] {
        let mut more = edge(value);
        more.get_document_mut("cursor").unwrap().insert("id", 7_i64);
        assert_eq!(page_with_edge(more).await, (only_the_first(), asked));
    }
}

/// The key that is missing in the first answer comes at the start of the last one.
#[tokio::test]
async fn a_key_that_comes_with_the_next_answer_is_refused() {
    let session = connected(|command| {
        let sent = Document::try_from(command).unwrap().to_string();
        match name_of(command) {
            "listCollections" => documents(vec![listed("carts")]),
            "explain" => plan_with_index(),
            _ if sent.contains("$skip") => documents(vec![]),
            _ if sent.contains("$gt\": [\"$n\"") => {
                documents(vec![key(2), doc! { "_id": 3 }, key(3)])
            }
            _ => documents(vec![doc! { "_id": 2 }]),
        }
    })
    .await;
    let page = BrowseRequest {
        after: Some(PageKey(vec![Value::Int32(1), Value::Int32(1)])),
        limit: 5.try_into().unwrap(),
        ..page_by_n()
    };
    let refused = session.browse(&page).await;
    assert!(
        matches!(refused, Err(EngineError::Driver(_))),
        "{refused:?}"
    );
}
