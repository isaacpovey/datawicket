use datawicket_core::operation::Operation;
use serde_json::json;

use super::{console::Console, on_each_version, server::Server};

on_each_version!(labels);

const SCHEMA: &str = include_str!("labels.sql");
/// Every labelling bug adds a row.
const LABELS: &str = include_str!("labels.txt");

async fn labels(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    let rows = LABELS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let mut wrong = vec![];
    for row in rows {
        let source = row.splitn(3, '|').nth(2).unwrap().trim();
        let operations = console.session.prepare(source).await.unwrap().operations;
        let labelled: Vec<_> = operations.iter().map(as_row).collect();
        if labelled != [row.trim_end_matches(source)] {
            wrong.push(format!("{row}\n  got {}", labelled.join("\n")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn as_row(operation: &Operation) -> String {
    let label = [json!(operation.risk)]
        .into_iter()
        .chain(operation.traits.iter().map(|reason| json!(reason)));
    let objects = operation.objects.iter().map(|object| {
        let path = object.path.as_slice();
        path.get(1..)
            .filter(|path| !path.is_empty())
            .unwrap_or(path)
            .join(".")
    });
    let label: Vec<_> = label
        .filter_map(|word| word.as_str().map(str::to_owned))
        .collect();
    let objects: Vec<_> = objects.collect();
    format!("{} | {} | ", label.join(" "), objects.join(" ")).replace("|  |", "| |")
}
