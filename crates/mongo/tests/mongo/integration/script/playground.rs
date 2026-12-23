use datawicket_core::{
    engine::{EngineError, Refusal, RunRequest},
    operation::Risk,
    value::Value,
};

use super::{super::on_each_version, Playground, UpTo, request};

on_each_version!(
    the_script_in_the_mock_up,
    a_missing_field_deletes_nothing,
    a_refused_drop_stops_the_script
);

const MOCK_UP: &str = r#"
const since = ISODate("2026-12-01");
const stale = db.carts
  .find({ status: "open", updatedAt: { $lt: since } })
  .sort({ total: -1 })
  .limit(50)
  .toArray();

for (const cart of stale) {
  const user = db.users.findOne({ _id: cart.userId });
  if (user.plan) print(user.email, cart.total);
}
"#;

async fn the_script_in_the_mock_up(version: &str) {
    let playground = Playground::start(version).await;
    playground.server.seed().await;
    let before = playground.fingerprint().await;

    let ran = playground.run(MOCK_UP).await;

    let summary = ran.outcome.unwrap();
    assert!(!summary.truncated);
    assert_eq!(ran.started.len(), 51);
    assert!(ran.started.iter().all(|it| it.risk == Risk::Read));
    assert_eq!(ran.started[0].summary, "find carts");
    assert!(
        ran.started[1..]
            .iter()
            .all(|it| it.summary == "findOne users")
    );
    let counts: Vec<_> = ran.done.values().map(|done| done.returned.count).collect();
    assert_eq!(counts, [vec![50], vec![1; 50]].concat());
    assert!(!ran.printed.is_empty() && ran.printed.len() <= 50);
    assert_eq!(playground.fingerprint().await, before);

    // What each operation returned is still there, and so is the variable
    assert_eq!(ran.done[&0].returned.values.len(), 50);
    let (_, stale) = ran
        .results
        .iter()
        .find(|(label, _)| label == "stale")
        .unwrap();
    assert!(matches!(stale, Value::Array(carts) if carts.len() == 50));
}

async fn a_missing_field_deletes_nothing(version: &str) {
    let playground = Playground::start(version).await;
    let source = "
        db.users.insertMany([{ a: 1 }, { a: 2 }, {}]);
        const missing = db.users.findOne({ a: 3 }) ?? {};
        db.users.deleteMany({ _id: missing.id });
    ";
    let ran = playground.run(source).await;
    assert!(matches!(ran.outcome, Err(EngineError::Query { .. })));
    assert_eq!(ran.started.len(), 2);
    assert_eq!(playground.count("users").await, 3);
}

async fn a_refused_drop_stops_the_script(version: &str) {
    let playground = Playground::start(version).await;
    let prepare =
        "db.carts.insertMany([{ a: 1 }, { a: 1 }, { a: 2 }]); db.carts.createIndex({ a: 1 })";
    playground.run(prepare).await.outcome.unwrap();

    let source = "
        const open = db.carts.find();
        open.next();
        db.carts.updateMany({ a: 1 }, { $set: { seen: true } });
        try { db.carts.dropIndex('a_1') } catch { db.carts.deleteOne({ a: 2 }) }
        db.carts.deleteOne({ a: 2 });
    ";
    let gate = UpTo::new(Risk::Change);
    let ran = playground
        .run_with(RunRequest {
            gate: gate.clone(),
            ..request(source)
        })
        .await;

    let Err(EngineError::Refused(Refusal::NeedsApproval(refused))) = &ran.outcome else {
        panic!("{:?}", ran.outcome);
    };
    assert_eq!(refused.summary, "dropIndex carts");
    let started: Vec<_> = ran.started.iter().map(|it| it.summary.as_str()).collect();
    assert_eq!(started, ["find carts", "updateMany carts"]);
    assert_eq!(ran.done[&1].affected, Some(2));
    // Also for the cursor that was still open
    assert_eq!(ran.done[&0].returned.count, 1);
    assert_eq!(ran.done[&0].returned.values.len(), 1);
    assert_eq!(gate.asked().len(), 3);

    assert_eq!(playground.count("carts").await, 3);
    let indexes = playground
        .value("db.carts.getIndexes().map(({ name }) => name)")
        .await;
    let names = ["_id_", "a_1"].map(|name| Value::Text(name.to_owned()));
    assert_eq!(indexes, Value::Array(names.to_vec()));
}
