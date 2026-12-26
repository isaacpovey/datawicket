use std::{
    collections::{BTreeSet, HashSet},
    iter,
};

use datawicket_core::{
    engine::Prepared,
    operation::{Operation, Risk, Trait},
};
use datawicket_js::{ScanOutcome, find_calls, static_scan};

use crate::{preview::written_collection, value::plain_name};

const HIGH: [&str; 12] = [
    "$out",
    "adminCommand",
    "createCollection",
    "createIndex",
    "createIndexes",
    "drop",
    "dropDatabase",
    "dropIndex",
    "dropIndexes",
    "mapReduce",
    "renameCollection",
    "runCommand",
];
const CHANGE: [&str; 15] = [
    "$accumulator",
    "$function",
    "$merge",
    "$where",
    "bulkWrite",
    "deleteMany",
    "deleteOne",
    "findOneAndDelete",
    "findOneAndReplace",
    "findOneAndUpdate",
    "insertMany",
    "insertOne",
    "replaceOne",
    "updateMany",
    "updateOne",
];

/// Of the text of each change that a script names. Calls inside each other hold the same text again,
/// so whole ones could take far more memory than the script.
const NAMED_BYTES: usize = 1024;

/// A guess from the words in the script, to show before it runs. The gate sees what the script
/// really does.
pub(crate) fn prepare(source: &str) -> Prepared {
    let may_use = |names: &[&str]| static_scan(source, names) == ScanOutcome::MayExceed;
    let (risk, traits) = match () {
        // It can reach a method without naming it
        () if may_use(&[]) => (Risk::High, BTreeSet::from([Trait::NotUnderstood])),
        () if may_use(&HIGH) => (Risk::High, BTreeSet::new()),
        () if may_use(&CHANGE) => (Risk::Change, BTreeSet::new()),
        () => (Risk::Read, BTreeSet::new()),
    };
    let whole = Operation {
        summary: "script".to_owned(),
        source: source.to_owned(),
        risk,
        objects: vec![],
        traits,
    };
    Prepared {
        operations: iter::once(whole).chain(named_changes(source)).collect(),
        complete: false,
        schema: None,
    }
}

/// Reads nothing longer, because in a chain of calls each one holds all before it.
fn collection_of(object: &str) -> Option<String> {
    (object.len() <= NAMED_BYTES).then(|| written_collection(object))?
}

/// Each once, however often the script names it.
fn named_changes(source: &str) -> Vec<Operation> {
    let mut seen = HashSet::new();
    let methods = [HIGH.as_slice(), &CHANGE].concat();
    let calls = find_calls(source, &methods).into_iter();
    let operations = calls.map(|call| Operation {
        summary: match collection_of(call.object) {
            Some(collection) => format!("{} {}", call.method, plain_name(&collection)),
            None => call.method.to_owned(),
        },
        source: call.text[..call.text.floor_char_boundary(NAMED_BYTES)].to_owned(),
        risk: match HIGH.contains(&call.method) {
            true => Risk::High,
            false => Risk::Change,
        },
        objects: vec![],
        traits: BTreeSet::new(),
    });
    operations
        .filter(|operation| seen.insert(operation.summary.clone()))
        .collect()
}
