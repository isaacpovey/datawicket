use std::collections::BTreeSet;

use datawicket_core::{
    engine::Prepared,
    operation::{Operation, Risk, Trait},
};
use datawicket_js::{ScanOutcome, static_scan};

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
    Prepared {
        operations: vec![Operation {
            summary: "script".to_owned(),
            source: source.to_owned(),
            risk,
            objects: vec![],
            traits,
        }],
        complete: false,
    }
}
