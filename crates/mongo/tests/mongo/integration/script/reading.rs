use datawicket_core::{
    engine::RunRequest,
    operation::{Risk, Trait},
    value::Value,
};
use mongodb::bson::doc;

use super::{super::on_each_version, Access, Playground, Server, UpTo, request};

on_each_version!(
    reads_change_nothing,
    closes_a_live_cursor_alongside_an_exhausted_one,
    no_write_passes_as_a_read,
    every_operator_of_the_server_is_known,
);

const FILL: &str = "
    db.carts.insertMany([{ _id: 1, a: 1, tags: ['x', 'y'] }, { _id: 2, a: 2 }, { _id: 3 }]);
    db.carts.createIndex({ a: 1 });
    db.getSiblingDB('other').users.insertMany([{ _id: 1 }, { _id: 2 }]);
";

/// A read, and what it comes to as JSON.
const READS: &[(&str, &str)] = &[
    (
        "db.carts.find({ a: 1 })",
        r#"[{"_id":1,"a":1,"tags":["x","y"]}]"#,
    ),
    (
        "db.carts.find({}, { a: 1 }).sort({ _id: -1 }).skip(1).limit(1)",
        r#"[{"_id":2,"a":2}]"#,
    ),
    (
        "db.carts.find({}, { a: 1 }).project({ _id: 1 }).batchSize(1).toArray()",
        r#"[{"_id":1},{"_id":2},{"_id":3}]"#,
    ),
    (
        "db.carts.find({}, {}, { sort: { _id: -1 }, limit: 1 }).toArray()",
        r#"[{"_id":3}]"#,
    ),
    (
        "db.carts.find().sort({ _id: 1 }).map((it) => it._id).toArray()",
        "[1,2,3]",
    ),
    (
        "db.carts.find({ a: { $gte: 2 } }).hint({ a: 1 }).maxTimeMS(1000).count()",
        "1",
    ),
    ("db.carts.find().limit(2).count()", "2"),
    ("db.carts.findOne({ a: 2 })", r#"{"_id":2,"a":2}"#),
    ("db.carts.findOne({ a: 9 })", "null"),
    (
        "db.carts.findOne({ a: 2 }, null, { batchSize: 0 })",
        r#"{"_id":2,"a":2}"#,
    ),
    (
        "const it = db.carts.find({ a: 2 }); [it.hasNext(), it.next(), it.hasNext(), it.next()]",
        r#"[true,{"_id":2,"a":2},false,null]"#,
    ),
    ("db.carts.countDocuments()", "3"),
    (
        "db.carts.countDocuments({ a: { $exists: true } }, { skip: 1 })",
        "1",
    ),
    ("db.carts.countDocuments({ a: 9 })", "0"),
    ("db.carts.estimatedDocumentCount()", "3"),
    ("db.carts.distinct('tags')", r#"["x","y"]"#),
    ("db.carts.distinct('a', { a: { $gt: 1 } })", "[2]"),
    (
        "db.carts.aggregate([{ $group: { _id: null, sum: { $sum: '$a' } } }])",
        r#"[{"_id":null,"sum":3}]"#,
    ),
    (
        "db.carts.aggregate([{ $facet: { n: [{ $count: 'n' }] } }]).toArray()",
        r#"[{"n":[{"n":3}]}]"#,
    ),
    (
        "db.aggregate([{ $documents: [{ a: 1 }] }]).next()",
        r#"{"a":1}"#,
    ),
    (
        "db.carts.getIndexes().map((it) => it.name)",
        r#"["_id_","a_1"]"#,
    ),
    ("db.getCollectionNames()", r#"["carts"]"#),
    ("db.getSiblingDB('other').users.find().count()", "2"),
    ("db.runCommand({ count: 'carts' }).n", "3"),
    ("db.runCommand('ping').ok", "1"),
    (
        "db.adminCommand({ listDatabases: 1, nameOnly: true }).ok",
        "1",
    ),
    // An int on MongoDB 6 and a long on 8
    ("Number(db.runCommand({ dbStats: 1 }).collections)", "1"),
    (
        "typeof db.carts.find({ a: 1 }).explain('executionStats').executionStats",
        r#""object""#,
    ),
    (
        "typeof db.carts.aggregate([{ $sort: { a: 1 } }]).explain()",
        r#""object""#,
    ),
    (
        "db.getSiblingDB('admin').aggregate([{ $currentOp: {} }]).toArray().length > 0",
        "true",
    ),
    ("await db.carts.countDocuments()", "3"),
];

async fn closes_a_live_cursor_alongside_an_exhausted_one(version: &str) {
    let server = Server::start(version, Access::ReplicaSet).await;
    let playground = Playground::on(server).await;
    let source = "
        db.carts.insertMany([{a: 1}, {a: 2}]);
        const open = () => db.runCommand({find: 'carts', batchSize: 1}).cursor.id;
        const finished = open();
        const live = open();
        const more = db.runCommand({getMore: finished, collection: 'carts'});
        const closed = db.runCommand({killCursors: 'carts', cursors: [finished, live]});
        more.cursor.nextBatch.length === 1 &&
            closed.cursorsKilled.length === 1 && closed.cursorsNotFound.length === 1";
    assert_eq!(playground.value(source).await, Value::Bool(true));
    assert_eq!(playground.busy().await, 0);
}

async fn reads_change_nothing(version: &str) {
    let playground = Playground::start(version).await;
    playground.run(FILL).await.outcome.unwrap();
    let before = playground.fingerprint().await;
    for (source, expected) in READS {
        let ran = playground.run(source).await;
        ran.value();
        assert!(
            ran.started.iter().all(|it| it.risk == Risk::Read),
            "{source}"
        );
        assert_eq!(ran.started.len(), ran.done.len(), "{source}");

        let (all_but_last, last) = source.rsplit_once("; ").unwrap_or(("", source));
        // Of a cursor too
        let is_list = matches!(ran.value(), Value::Array(_)) && last.starts_with("db.");
        let last = match is_list {
            true => format!("[...{last}]"),
            false => last.to_owned(),
        };
        let as_json = format!("{all_but_last}; JSON.stringify({last})");
        let json = playground.value(&as_json).await;
        assert_eq!(json, Value::Text((*expected).to_owned()), "{source}");
    }
    assert_eq!(playground.fingerprint().await, before);
}

/// Every one of these changes something when it may.
const WRITES: &[&str] = &[
    "db.carts.aggregate([{ $out: 'copy' }]).toArray()",
    "db.carts.aggregate([{ $out: 'copy' }]); 1",
    "db.carts.aggregate([{ $merge: 'copy' }]); 1",
    "db.carts.aggregate([{ $out: { db: 'other', coll: 'users' } }]).toArray()",
    "db.carts.aggregate([{ $merge: 'copy' }])",
    "db.carts.aggregate([{ $merge: { into: { db: 'other', coll: 'users' }, whenMatched: 'replace', whenNotMatched: 'discard' } }]).hasNext()",
    "for (const it of db.carts.aggregate([{ $merge: 'copy' }], { cursor: { batchSize: 0 } })) print(it)",
    "db.aggregate([{ $documents: [{ a: 1 }] }, { $merge: 'copy' }]).toArray()",
    "db.runCommand({ aggregate: 'carts', pipeline: [{ $out: 'copy' }], cursor: {} })",
    "db.runCommand({ aggregate: 1, pipeline: [{ $documents: [{}] }, { $out: 'copy' }], cursor: {} })",
    "db.runCommand({ insert: 'carts', documents: [{}] })",
    "db.runCommand({ update: 'carts', updates: [{ q: { a: 1 }, u: { a: 5 } }] })",
    "db.runCommand({ delete: 'carts', deletes: [{ q: { a: 1 }, limit: 1 }] })",
    "db.runCommand({ findAndModify: 'carts', query: { a: 1 }, remove: true })",
    "db.runCommand({ findandmodify: 'carts', query: { a: 1 }, update: { a: 5 } })",
    "db.runCommand({ mapReduce: 'carts', map: 'function() { emit(1, 1) }', reduce: 'function() { return 1 }', out: 'copy' })",
    "db.runCommand({ mapreduce: 'carts', map: 'function() { emit(1, 1) }', reduce: 'function() { return 1 }', out: 'copy' })",
    "db.runCommand({ create: 'copy' })",
    "db.runCommand({ create: 'copy', viewOn: 'carts', pipeline: [] })",
    "db.runCommand({ createIndexes: 'carts', indexes: [{ key: { b: 1 }, name: 'b' }] })",
    "db.runCommand({ dropIndexes: 'carts', index: 'a_1' })",
    "db.runCommand({ deleteIndexes: 'carts', index: 'a_1' })",
    "db.runCommand({ collMod: 'carts', validator: { a: 1 } })",
    "db.runCommand({ convertToCapped: 'carts', size: 4096 })",
    "db.runCommand({ cloneCollectionAsCapped: 'carts', toCollection: 'copy', size: 4096 })",
    "db.runCommand({ drop: 'carts' })",
    "db.runCommand({ dropDatabase: 1 })",
    "db.runCommand('dropDatabase')",
    "db.adminCommand({ renameCollection: 'activity.carts', to: 'activity.copy' })",
    "db.carts.renameCollection('copy')",
    "db.carts.drop()",
    "db.dropDatabase()",
    "db.getSiblingDB('other').dropDatabase()",
    "db.createCollection('copy')",
    "db.carts.createIndex({ b: 1 })",
    "db.carts.createIndexes([{ b: 1 }])",
    "db.carts.dropIndex('a_1')",
    "db.carts.dropIndex({ a: 1 })",
    "db.carts.dropIndexes()",
    "db.carts.insertOne({})",
    "db.carts.insertMany([{}])",
    "db.carts.updateOne({}, { $set: { a: 5 } })",
    "db.carts.updateMany({}, [{ $set: { a: 5 } }])",
    "db.carts.replaceOne({}, { a: 5 })",
    "db.carts.deleteOne({})",
    "db.carts.deleteMany({})",
    "db.carts.findOneAndUpdate({}, { $set: { a: 5 } })",
    "db.carts.findOneAndReplace({}, { a: 5 })",
    "db.carts.findOneAndDelete({})",
    "db.carts.bulkWrite([{ deleteOne: { filter: {} } }])",
    "const { insertOne } = db.carts; insertOne.call(db.carts, {})",
    "db['carts']['insert' + 'One']({})",
];

async fn no_write_passes_as_a_read(version: &str) {
    let playground = Playground::start(version).await;
    for source in WRITES {
        for name in ["activity", "other"] {
            playground.driver.database(name).drop().await.unwrap();
        }
        playground.run(FILL).await.outcome.unwrap();
        let before = playground.fingerprint().await;

        let gate = UpTo::new(Risk::Read);
        let only_reads = RunRequest {
            gate: gate.clone(),
            ..request(source)
        };
        assert!(
            playground.run_with(only_reads).await.outcome.is_err(),
            "{source}"
        );
        assert_eq!(gate.asked().len(), 1, "{source}");
        // Whatever the gate says
        let read_only = RunRequest {
            read_only: true,
            ..request(source)
        };
        assert!(
            playground.run_with(read_only).await.outcome.is_err(),
            "{source}"
        );
        assert_eq!(playground.fingerprint().await, before, "{source}");

        let ran = playground.run(source).await;
        assert!(ran.outcome.is_ok(), "{source}: {:?}", ran.outcome);
        assert_ne!(playground.fingerprint().await, before, "{source}");
    }
}

/// What the server counts the use of, but does not document.
const NOT_DOCUMENTED: [&str; 7] = [
    "$listExtensions",
    "$listMqlEntities",
    "$mergeCursors",
    "$operationMetrics",
    "$queue",
    "$setMetadata",
    "$setVariableFromSubPipeline",
];

async fn every_operator_of_the_server_is_known(version: &str) {
    let playground = Playground::start(version).await;
    let admin = playground.driver.database("admin");
    let status = admin.run_command(doc! { "serverStatus": 1 }).await.unwrap();
    let metrics = status.get_document("metrics").unwrap();
    let operators = metrics.get_document("operatorCounters").unwrap();
    let names = operators
        .values()
        .flat_map(|counters| counters.as_document().unwrap().keys())
        .chain(metrics.get_document("aggStageCounters").unwrap().keys())
        .filter(|name| name.starts_with('$') && !name.starts_with("$_"));
    let mut known = 0;
    for name in names {
        let gate = UpTo::new(Risk::Read);
        let source = format!("db.carts.aggregate([{{ {name}: 'carts' }}]).toArray()");
        drop(
            playground
                .run_with(RunRequest {
                    gate: gate.clone(),
                    ..request(&source)
                })
                .await,
        );
        let is_known = !gate.asked()[0].traits.contains(&Trait::NotUnderstood);
        assert_eq!(is_known, !NOT_DOCUMENTED.contains(&name.as_str()), "{name}");
        known += usize::from(is_known);
    }
    assert!(known > 200, "{known}");
}
