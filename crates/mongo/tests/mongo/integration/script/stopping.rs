use std::{num::NonZeroU64, sync::Arc, time::Duration};

use datawicket_core::{
    engine::{EngineError, Limits, RunRequest, Stop},
    operation::Risk,
    value::Value,
};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::{
    super::{
        on_each_version,
        relay::{Fate, Trouble},
        rights::signed_in,
        server::{Access, PASSWORD, Server},
    },
    Playground, Ran, UpTo, request,
};

on_each_version!(
    cancelling_ends_the_work_on_the_server,
    every_way_to_stop,
    a_server_that_cannot_be_told_to_stop,
    a_write_whose_answer_is_lost,
    with_few_rights,
    results_stay_within_limits
);

/// Not every command takes a `$where`.
const FUNCTION: &str = "const slow = { $expr: { $function: { body: 'function() { sleep(1000); return true }', args: [], lang: 'js' } } };";

/// Each runs for minutes, unless something ends it.
const SLOW: &[&str] = &[
    "db.slow.find({ $where: 'sleep(1000) || true' }).toArray()",
    "db.slow.findOne({ $where: 'sleep(1000)' })",
    "db.slow.find({ $where: 'sleep(1000) || true' }).count()",
    "db.slow.countDocuments(slow)",
    "db.slow.distinct('_id', slow)",
    "db.slow.aggregate([{ $match: slow }, { $group: { _id: 1 } }])",
    "db.slow.aggregate([{ $match: slow }, { $merge: 'copy' }])",
    "db.slow.updateMany(slow, { $set: { a: 1 } })",
    "db.slow.deleteMany({ $where: 'sleep(1000)' })",
    "db.slow.findOneAndDelete({ $where: 'sleep(1000)' })",
    "db.runCommand({ aggregate: 'slow', pipeline: [{ $match: slow }], cursor: { batchSize: 200 } })",
    "for (const it of db.slow.find(slow).batchSize(1)) print(it)",
    "db.slow_view.find().toArray()",
];

impl Playground {
    async fn with_slow_documents(version: &str) -> Arc<Self> {
        let playground = Self::start(version).await;
        let fill = "db.slow.insertMany(Array.from({ length: 200 }, (_, _id) => ({ _id })))";
        playground.run(fill).await.outcome.unwrap();
        let view = format!(
            "{FUNCTION} db.createCollection('slow_view', {{ viewOn: 'slow', pipeline: [{{ $match: slow }}] }})"
        );
        playground.run(&view).await.outcome.unwrap();
        Arc::new(playground)
    }

    async fn until_busy(&self) {
        let busy = async {
            while self.busy().await == 0 {
                sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(Duration::from_secs(20), busy).await.unwrap();
    }

    async fn until_idle(&self) {
        let idle = async {
            while self.busy().await > 0 {
                sleep(Duration::from_millis(50)).await;
            }
        };
        timeout(Duration::from_secs(5), idle).await.unwrap();
    }

    /// Starts a script and returns once the server is busy with it.
    async fn start_slow(self: &Arc<Self>, request: RunRequest) -> tokio::task::JoinHandle<Ran> {
        let playground = Arc::clone(self);
        let running = tokio::spawn(async move { playground.run_with(request).await });
        self.until_busy().await;
        running
    }
}

async fn cancelling_ends_the_work_on_the_server(version: &str) {
    let playground = Playground::with_slow_documents(version).await;
    for source in SLOW {
        let cancel = CancellationToken::new();
        let slow = RunRequest {
            cancel: cancel.clone(),
            ..request(&format!("{FUNCTION} {source}"))
        };
        let running = playground.start_slow(slow).await;
        let asked = Instant::now();
        cancel.cancel();
        let ran = running.await.unwrap();
        assert_eq!(ran.outcome, Err(EngineError::Cancelled), "{source}");
        // It is over on the server by the time the run says so
        assert_eq!(playground.busy().await, 0, "{source}");
        assert!(asked.elapsed() < Duration::from_secs(4), "{source}");
    }
}

async fn every_way_to_stop(version: &str) {
    let playground = Playground::with_slow_documents(version).await;
    when_time_is_up(&playground).await;
    when_nobody_listens(&playground).await;
    with_an_open_cursor(&playground).await;

    let running = playground.start_slow(request(SLOW[0])).await;
    // The server would stop by itself too, if nobody could tell it to
    let work = playground.work().await;
    let limit = work[0].get_document("command").unwrap().get("maxTimeMS");
    let limit = limit.and_then(|limit| limit.as_i64().or(limit.as_i32().map(i64::from)));

    playground.session.close().await;
    assert_eq!(running.await.unwrap().outcome, Err(EngineError::Lost));
    playground.until_idle().await;
    // A failure while the script still runs would hang, as the container cannot be removed then
    assert!((50_000..=61_000).contains(&limit.unwrap()));
}

async fn a_server_that_cannot_be_told_to_stop(version: &str) {
    let playground = Playground::with_slow_documents(version).await;
    let looks_for_work = Trouble {
        word: "allUsers",
        fate: Fate::Swallowed,
    };
    let playground = Arc::into_inner(playground).unwrap();
    let playground = Arc::new(playground.behind(looks_for_work).await);
    let update = "db.slow.updateMany(slow, { $set: { a: 1 } })";
    let slow = request(&format!("{FUNCTION} {update}"));
    let cancel = slow.cancel.clone();
    let running = playground.start_slow(slow).await;
    cancel.cancel();
    let ran = running.await.unwrap();
    let unconfirmed = EngineError::StopUnconfirmed(Stop::Cancelled);
    assert_eq!(ran.outcome, Err(unconfirmed));
    assert!(ran.done.is_empty());
}

async fn a_write_whose_answer_is_lost(version: &str) {
    let playground = Playground::start(version).await;
    let fill = "db.carts.insertOne({ _id: 1, price: 1 })";
    playground.run(fill).await.outcome.unwrap();
    let playground = playground
        .behind(Trouble {
            word: "$inc",
            fate: Fate::AnswerLost,
        })
        .await;
    let ran = playground
        .run("db.carts.updateMany({}, { $inc: { price: 1 } })")
        .await;
    assert_eq!(ran.outcome, Err(EngineError::Lost));
    assert!(ran.done.is_empty());
    let changed = playground.value("db.carts.findOne().price").await;
    assert_eq!(changed, Value::Int32(2));
}

async fn when_time_is_up(playground: &Playground) {
    let limits = Limits {
        time: Duration::from_secs(1),
        ..request("").limits
    };
    let too_slow = |source| RunRequest {
        limits,
        ..request(source)
    };
    let ran = playground.run_with(too_slow(SLOW[0])).await;
    assert_eq!(ran.outcome, Err(EngineError::TimedOut(limits.time)));
    assert_eq!(playground.busy().await, 0);

    // The script itself is what takes long
    let source = "db.slow.findOne(); while (true) {}";
    let ran = playground.run_with(too_slow(source)).await;
    assert_eq!(ran.outcome, Err(EngineError::TimedOut(limits.time)));
    assert_eq!(ran.done[&0].returned.count, 1);
}

async fn when_nobody_listens(playground: &Playground) {
    let handle = playground.session.run(request(SLOW[0])).await.unwrap();
    playground.until_busy().await;
    drop(handle);
    playground.until_idle().await;
}

/// What a script read is told, also when it is stopped before the end.
async fn with_an_open_cursor(playground: &Arc<Playground>) {
    let slow = SLOW[0];
    let source =
        format!("const some = db.slow.find().batchSize(10); some.next(); some.next(); {slow}");
    let cancel = CancellationToken::new();
    let stopped = RunRequest {
        cancel: cancel.clone(),
        ..request(&source)
    };
    let running = playground.start_slow(stopped).await;
    while playground.busy().await < 2 {
        sleep(Duration::from_millis(20)).await;
    }
    cancel.cancel();
    let ran = running.await.unwrap();
    assert_eq!(ran.outcome, Err(EngineError::Cancelled));
    assert_eq!(ran.done.keys().collect::<Vec<_>>(), [&0]);
    assert_eq!(ran.done[&0].returned.values.len(), 2);
}

/// Most people may not see or stop the work of others.
async fn with_few_rights(version: &str) {
    let server = Server::start(version, Access::Password).await;
    let user = format!(
        "db.slow.insertMany(Array.from({{ length: 200 }}, (_, _id) => ({{ _id }})));
        db.getSiblingDB('admin').createUser({{ user: 'reader', pwd: '{PASSWORD}', roles: [{{ role: 'read', db: 'activity' }}] }});"
    );
    server.script(&user).await;
    let session = signed_in(&server, "reader").await;
    let own_work = "db.getSiblingDB('admin').aggregate([{ $currentOp: { allUsers: false } }, { $match: { 'command.find': 'slow' } }]).toArray().length";
    let busy = async || {
        let run = session.run(request(own_work)).await.unwrap();
        Ran::read(run).await.value().clone()
    };

    let cancel = CancellationToken::new();
    let slow = RunRequest {
        cancel: cancel.clone(),
        ..request(
            "db.getSiblingDB('activity').slow.find({ $where: 'sleep(1000) || true' }).toArray()",
        )
    };
    let running = session.run(slow).await.unwrap();
    while busy().await == Value::Int32(0) {
        sleep(Duration::from_millis(20)).await;
    }
    cancel.cancel();
    assert_eq!(
        Ran::read(running).await.outcome,
        Err(EngineError::Cancelled)
    );
    assert_eq!(busy().await, Value::Int32(0));
}

async fn results_stay_within_limits(version: &str) {
    let playground = Playground::start(version).await;
    let fill = "
        const text = 'x'.repeat(1_000_000);
        for (let i = 0; i < 160; i++) db.large.insertOne({ _id: i, text });
        db.small.insertMany(Array.from({ length: 1000 }, (_, _id) => ({ _id })));
    ";
    playground.run(fill).await.outcome.unwrap();

    // More than a script may hold, and more than its operations may keep
    let source =
        "let count = 0; for (const { text } of db.large.find()) count += text.length; count";
    let ran = playground.run(source).await;
    assert_eq!(ran.value(), &Value::Int32(160_000_000));
    let returned = &ran.done[&0].returned;
    assert_eq!(returned.count, 160);
    assert_eq!(returned.values.len(), 67);

    operations_share_what_is_kept(&playground).await;

    let ran = playground.run("db.large.find().toArray()").await;
    assert!(matches!(ran.outcome, Err(EngineError::Query { .. })));
    // It stops at its own limit, before the script's memory is full
    assert_eq!(ran.done[&0].returned.count, 68);

    let rows = |ran: &Ran| {
        let Value::Array(rows) = ran.value() else {
            panic!("{:?}", ran.value());
        };
        let summary = ran.outcome.clone().unwrap();
        (rows.len(), summary.returned, summary.truncated)
    };
    let ran = playground.run("db.small.find()").await;
    assert_eq!(rows(&ran), (500, 500, true));
    let ran = playground.run("db.small.find().limit(500)").await;
    assert_eq!(rows(&ran), (500, 500, false));
    let ran = playground.run("db.small.find().toArray()").await;
    assert_eq!(rows(&ran), (500, 500, true));
    // Without a limit on bytes, as an export asks for it
    for (bytes, expected) in [
        (NonZeroU64::new(5_000_000), (4, 4, true)),
        (None, (160, 160, false)),
    ] {
        let mut large = request("db.large.find()");
        large.limits.bytes = bytes;
        assert_eq!(rows(&playground.run_with(large).await), expected);
    }
    cursors_are_limited(&playground).await;
}

/// Each of the two would fit.
async fn operations_share_what_is_kept(playground: &Playground) {
    let source = "for (const from of [0, 100]) {
            for (const _ of db.large.find({ _id: { $gte: from } }).sort({ _id: 1 }).limit(40)) {}
        }";
    let ran = playground.run(source).await;
    assert!(ran.outcome.is_ok(), "{:?}", ran.outcome);
    let kept = |index: usize| {
        let returned = &ran.done[&index].returned;
        assert_eq!(returned.count, 40);
        let ids = returned.values.iter().map(|value| {
            let Value::Document(fields) = value else {
                panic!("{value:?}");
            };
            fields[0].1.clone()
        });
        Vec::from_iter(ids)
    };
    // The first of each, up to 64 MiB of both
    assert_eq!(kept(0), Vec::from_iter((0..40).map(Value::Int32)));
    assert_eq!(kept(1), Vec::from_iter((100..127).map(Value::Int32)));
}

async fn cursors_are_limited(playground: &Playground) {
    let gate = UpTo::new(Risk::High);
    let open = "const open = []; for (let i = 0; i < 21; i++) { open.push(db.small.find()); open[i].next() }";
    let ran = playground
        .run_with(RunRequest {
            gate: gate.clone(),
            ..request(open)
        })
        .await;
    assert!(matches!(ran.outcome, Err(EngineError::Query { .. })));
    assert_eq!((gate.asked().len(), ran.done.len()), (20, 20));
}
