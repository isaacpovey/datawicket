//! What a run shows, next to its limits.

use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

use datawicket_core::{
    engine::{Limits, RunEvent, RunHandle, RunRequest},
    value::Value,
};

use mongodb::bson::{Document, RawDocument, doc};

use super::{Allowing, on_server, only_plain_collections, request};
use crate::hostile_server::{documents, name_of};

/// Everything a script showed, and whether that was all.
struct Shown {
    results: Vec<Vec<Value>>,
    printed: Vec<String>,
    returned: u64,
    truncated: bool,
}

async fn show(source: &str, (rows, bytes): (u64, Option<u64>)) -> Shown {
    let mut request = request(source, Arc::new(Allowing::default()));
    request.limits = Limits {
        rows: NonZeroU64::new(rows).unwrap(),
        bytes: bytes.and_then(NonZeroU64::new),
        ..request.limits
    };
    let session = on_server(only_plain_collections).await;
    let mut run = session.run(request).await.unwrap();
    let mut shown = Shown {
        results: vec![],
        printed: vec![],
        returned: 0,
        truncated: false,
    };
    while let Some(event) = run.events.recv().await {
        if let RunEvent::Print(text) = event {
            shown.printed.push(text);
        } else if let RunEvent::Result { label, value } = event {
            let Value::Array(rows) = value else {
                panic!("{label}: {value:?}");
            };
            shown.results.push(rows);
        } else if let RunEvent::MoreItems(more) = event {
            shown.results.last_mut().unwrap().extend(more);
        } else if let RunEvent::Finished(outcome) = event {
            let summary = outcome.unwrap();
            shown.returned = summary.returned;
            shown.truncated = summary.truncated;
        }
    }
    shown
}

fn numbers(numbers: impl IntoIterator<Item = i32>) -> Vec<Value> {
    numbers.into_iter().map(Value::Int32).collect()
}

#[tokio::test]
async fn every_result_may_have_all_its_rows() {
    let source = "const a = [1, 2, 3, 4]; const b = [5, 6, 7]; print('x'); [8]";
    let shown = show(source, (3, None)).await;
    assert_eq!(
        shown.results,
        [numbers(1..=3), numbers(5..=7), numbers([8])]
    );
    assert_eq!(shown.printed, ["x"]);
    assert_eq!((shown.returned, shown.truncated), (7, true));

    let shown = show("const a = [1, 2, 3]; [4, 5, 6]", (3, None)).await;
    assert_eq!((shown.returned, shown.truncated), (6, false));
}

/// Two results and what is printed share it.
#[tokio::test]
async fn everything_shown_together_has_a_number_of_bytes() {
    let row = u64::try_from(Value::Int32(1).size()).unwrap();
    let source = "print('x'.repeat(10)); const a = [1, 2]; [3, 4]";
    for (rows_that_fit, expected) in [
        (4, vec![numbers([1, 2]), numbers([3, 4])]),
        (3, vec![numbers([1, 2]), numbers([3])]),
        (1, vec![numbers([1]), numbers([])]),
    ] {
        let shown = show(source, (3, Some(10 + rows_that_fit * row))).await;
        assert_eq!(shown.results, expected);
        assert_eq!(shown.printed.len(), 1);
        assert_eq!(shown.returned, rows_that_fit);
        assert_eq!(shown.truncated, rows_that_fit < 4);
    }
    // Nothing is shown after what did not fit, even if it is small
    let shown = show("print('x'.repeat(200)); print('y'); [1]", (3, Some(150))).await;
    assert_eq!(shown.printed, Vec::<String>::new());
    assert_eq!(shown.results, [[]]);
    assert_eq!((shown.returned, shown.truncated), (0, true));
}

/// Only an export has no limit on the size.
#[tokio::test]
async fn a_cursor_at_the_end_can_give_more_than_fits_into_memory() {
    const DOCUMENTS: i32 = 70;
    let sent = Arc::new(AtomicI32::new(0));
    let counted = Arc::clone(&sent);
    let session = on_server(move |command: &RawDocument| {
        let large = |id: i32| doc! { "_id": id, "text": "x".repeat(1_000_000) };
        let next = || {
            let id = counted.fetch_add(1, Ordering::SeqCst);
            let cursor = i64::from(id + 1 < DOCUMENTS);
            (cursor, large(id))
        };
        match name_of(command) {
            "find" => {
                let (cursor, document) = next();
                doc! { "ok": 1, "cursor": {
                    "id": cursor, "ns": "shop.carts", "firstBatch": [document],
                } }
            }
            "getMore" => {
                let (cursor, document) = next();
                doc! { "ok": 1, "cursor": {
                    "id": cursor, "ns": "shop.carts", "nextBatch": [document],
                } }
            }
            _ => documents(vec![]),
        }
    })
    .await;
    let request = request("db.carts.find()", Arc::new(Allowing::default()));
    let request = RunRequest {
        limits: Limits {
            rows: NonZeroU64::MAX,
            time: Duration::from_secs(60),
            ..request.limits
        },
        ..request
    };
    let mut run = session.run(request).await.unwrap();
    let mut rows = 0;
    let mut most_ahead = 0;
    while let Some(event) = run.events.recv().await {
        rows += i32::try_from(event.rows()).unwrap();
        most_ahead = most_ahead.max(sent.load(Ordering::SeqCst) - rows);
        if let RunEvent::Finished(outcome) = &event {
            assert!(!outcome.as_ref().unwrap().truncated);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(rows, DOCUMENTS);
    assert!(most_ahead < 20, "{most_ahead} documents were read ahead");
}

#[tokio::test]
async fn a_cursor_keeps_to_the_rows_also_without_a_limit_on_bytes() {
    let session = on_server(|command: &RawDocument| match name_of(command) {
        "find" => documents((0..5).map(|id| doc! { "_id": id }).collect()),
        _ => documents(vec![]),
    })
    .await;
    for (source, limit, expected, truncated) in [
        ("db.carts.find()", 3, 3, true),
        ("db.carts.find()", 5, 5, false),
        ("const it = db.carts.find(); it.next(); it", 5, 4, false),
        ("const it = db.carts.find(); it.toArray(); it", 5, 0, false),
    ] {
        let mut request = request(source, Arc::new(Allowing::default()));
        request.limits.rows = NonZeroU64::new(limit).unwrap();
        let mut run = session.run(request).await.unwrap();
        let mut events = vec![];
        while let Some(event) = run.events.recv().await {
            events.push(event);
        }
        let is_result = |event: &RunEvent| matches!(event, RunEvent::Result { .. });
        assert!(events.iter().any(is_result), "{source}");
        let Some(RunEvent::Finished(Ok(ended))) = events.last() else {
            panic!("{source}");
        };
        assert_eq!(
            (ended.returned, ended.truncated),
            (expected, truncated),
            "{source}"
        );
    }
}

/// The last document would fit where the one before it did not.
#[tokio::test]
async fn the_first_documents_of_an_operation_are_kept() {
    let session = on_server(|command: &RawDocument| match name_of(command) {
        "find" => {
            // Small enough for a script to hold two at a time
            let large = |id: i32| doc! { "_id": id, "text": "x".repeat(15_000_000) };
            documents((0..5).map(large).chain([doc! { "_id": 5 }]).collect())
        }
        _ => documents(vec![]),
    });
    let session = session.await;
    // Without a limit on bytes it is for a file, and nobody looks at the operations
    for (bytes, expected) in [(Some(NonZeroU64::MAX), (6, 4)), (None, (6, 0))] {
        let mut request = request(
            "for (const _ of db.carts.find()) {}",
            Arc::new(Allowing::default()),
        );
        request.limits.bytes = bytes;
        let run = session.run(request).await.unwrap();
        assert_eq!(counted_and_kept(run).await, expected);
    }
}

/// Of what the last operation returned.
async fn counted_and_kept(mut run: RunHandle) -> (u64, usize) {
    let mut last = None;
    while let Some(event) = run.events.recv().await {
        if let RunEvent::OperationDone { returned, .. } = event {
            last = returned;
        } else if let RunEvent::Finished(outcome) = event {
            outcome.unwrap();
        }
    }
    let last = last.unwrap();
    (last.count, last.values.len())
}

/// Deeper than a script can read.
fn deep() -> Document {
    (0..200).fold(doc! {}, |inner, _| doc! { "a": inner })
}

async fn numbers_from(
    answers: impl Fn(&RawDocument) -> Document + Send + Sync + 'static,
    source: &str,
) -> Vec<Value> {
    let session = on_server(answers).await;
    let request = request(source, Arc::new(Allowing::default()));
    let mut run = session.run(request).await.unwrap();
    let mut last = vec![];
    while let Some(event) = run.events.recv().await {
        if let RunEvent::Result {
            value: Value::Array(values),
            ..
        } = event
        {
            last = values;
        }
    }
    last
}

#[tokio::test]
async fn no_document_is_skipped_after_one_that_cannot_be_read() {
    let answers = |command: &RawDocument| match name_of(command) {
        "find" => documents(vec![doc! { "n": 1 }, deep(), doc! { "n": 3 }]),
        _ => documents(vec![]),
    };
    let source = "{
        const cursor = db.carts.find();
        const read = () => { try { return cursor.next()?.n ?? 0 } catch { return -1 } };
        globalThis.found = [read(), read(), read(), read()];
    }
    found";
    assert_eq!(numbers_from(answers, source).await, numbers([1, -1, 0, 0]));
}
