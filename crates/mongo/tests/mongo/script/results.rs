//! What a run shows, next to its limits.

use std::{num::NonZeroU64, sync::Arc};

use datawicket_core::{
    engine::{Limits, RunEvent},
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
    let source = "for (const _ of db.carts.find()) {}";
    let request = request(source, Arc::new(Allowing::default()));
    let mut run = session.await.run(request).await.unwrap();
    let mut done = None;
    let mut outcome = None;
    while let Some(event) = run.events.recv().await {
        if let RunEvent::OperationDone { returned, .. } = event {
            done = returned;
        } else if let RunEvent::Finished(result) = event {
            outcome = Some(result.map(|_| ()));
        }
    }
    assert_eq!(outcome, Some(Ok(())));
    let done = done.unwrap();
    assert_eq!((done.count, done.values.len()), (6, 4));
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
