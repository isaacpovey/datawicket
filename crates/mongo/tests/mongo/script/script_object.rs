//! What completion may suggest is exactly what works.

use datawicket_core::engine::{EngineError, Refusal};
use datawicket_mongo::ScriptObject;

use super::attempt;

const DATABASE: &[&str] = &[
    "getCollection('a')",
    "getSiblingDB('other')",
    "getName()",
    "getCollectionNames()",
    "aggregate([{ $currentOp: {} }], {})",
    "runCommand({ ping: 1 })",
    "adminCommand({ ping: 1 })",
    "createCollection('a', {})",
    "dropDatabase()",
];
const COLLECTION: &[&str] = &[
    "find({}, {}, {})",
    "findOne({}, {}, {})",
    "aggregate([], {})",
    "countDocuments({}, {})",
    "estimatedDocumentCount({})",
    "distinct('a', {}, {})",
    "getIndexes()",
    "insertOne({}, {})",
    "insertMany([{}], {})",
    "updateOne({}, { $set: { a: 1 } }, {})",
    "updateMany({}, { $set: { a: 1 } }, {})",
    "replaceOne({}, {}, {})",
    "deleteOne({}, {})",
    "deleteMany({}, {})",
    "findOneAndUpdate({}, { $set: { a: 1 } }, {})",
    "findOneAndReplace({}, {}, {})",
    "findOneAndDelete({}, {})",
    "bulkWrite([{ deleteOne: { filter: {} } }], {})",
    "createIndex({ a: 1 }, {})",
    "createIndexes([{ a: 1 }], {})",
    "dropIndex('a_1')",
    "dropIndexes(['a_1'])",
    "drop()",
    "renameCollection('b', true)",
    "getName()",
    "getFullName()",
    "getCollection('b')",
];
const CURSOR: &[&str] = &[
    "sort({ a: 1 })",
    "limit(1)",
    "skip(1)",
    "project({ a: 1 })",
    "projection({ a: 1 })",
    "hint({ a: 1 })",
    "collation({ locale: 'en' })",
    "maxTimeMS(1000)",
    "batchSize(1)",
    "toArray()",
    "next()",
    "hasNext()",
    "count()",
    "explain('queryPlanner')",
    "close()",
    "pretty()",
    "forEach(print)",
    "map(it => it).next()",
];

fn name(call: &str) -> &str {
    call.split('(').next().unwrap()
}

#[tokio::test]
async fn every_suggested_method_works() {
    for (object, value, calls) in [
        (ScriptObject::Database, "db", DATABASE),
        (ScriptObject::Collection, "db.users", COLLECTION),
        (ScriptObject::Cursor, "db.users.find()", CURSOR),
    ] {
        let suggested: Vec<_> = object.methods().map(|method| method.name).collect();
        let tried: Vec<_> = calls.iter().map(|call| name(call)).collect();
        assert_eq!(suggested, tried);
        for call in calls {
            let source = format!("{value}.{call}; 1");
            // A method that asks the server for something is refused, and not unknown
            assert!(
                matches!(
                    attempt(&source).await.outcome,
                    Ok(()) | Err(EngineError::Refused(Refusal::Denied))
                ),
                "{source}"
            );
        }
    }
}
