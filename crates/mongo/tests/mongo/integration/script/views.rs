use datawicket_core::{
    engine::{EngineError, Refusal, RunRequest},
    operation::{Risk, Trait::HiddenEffects},
    value::Value,
};

use super::{
    super::{
        on_each_version,
        rights::signed_in,
        server::{Access, PASSWORD, Server},
        views::{VIEWS, scripts_run},
    },
    Playground, Ran, UpTo, request,
};

on_each_version!(views_that_run_javascript, with_rights_on_some_names);

/// Every way to read each view that leads to JavaScript.
const READS: &[&str] = &[
    "db.runs.findOne()",
    "db.over.find()",
    "db.joined.countDocuments()",
    "db.walked.distinct('_id')",
    "db.united.aggregate([])",
    "db.united_inside.find().explain('executionStats')",
    "db.carts.aggregate([{ $lookup: { from: 'over', pipeline: [], as: 'all' } }])",
    "db.carts.aggregate([{ $facet: { all: [{ $sortByCount: '$total' }] } }, { $unionWith: 'runs' }])",
    "db.runCommand({ find: 'runs' })",
    "db.getSiblingDB('activity').runs.estimatedDocumentCount()",
];

async fn views_that_run_javascript(version: &str) {
    let playground = Playground::start(version).await;
    playground.server.script(VIEWS).await;
    let before = scripts_run(&playground.server).await;

    for name in ["carts", "plain", "also_plain"] {
        let only_reading = RunRequest {
            read_only: true,
            gate: UpTo::new(Risk::Read),
            ..request(&format!("db.{name}.find().toArray().length"))
        };
        let ran = playground.run_with(only_reading).await;
        assert_eq!(ran.value(), &Value::Int32(2), "{name}");
    }
    for source in READS {
        let gate = UpTo::new(Risk::Read);
        let ran = playground.run_with(RunRequest {
            gate: gate.clone(),
            ..request(source)
        });
        assert!(
            matches!(ran.await.outcome, Err(EngineError::Refused(_))),
            "{source}"
        );
        assert_eq!(gate.asked()[0].risk, Risk::Change, "{source}");
        assert!(gate.asked()[0].traits.contains(&HiddenEffects), "{source}");
        let ran = playground.run_with(RunRequest {
            read_only: true,
            ..request(source)
        });
        let refused = Err(EngineError::Refused(Refusal::Denied));
        assert_eq!(ran.await.outcome, refused, "{source}");
    }
    assert_eq!(scripts_run(&playground.server).await, before);

    for source in READS {
        playground.run(source).await.outcome.unwrap();
    }
    assert!(scripts_run(&playground.server).await > before);
}

/// Somebody who may read a view, but not what it is made of.
async fn with_rights_on_some_names(version: &str) {
    let server = Server::start(version, Access::Password).await;
    server.script(VIEWS).await;
    let user = format!(
        "const find = (collection) => ({{ resource: {{ db: 'activity', collection }}, actions: ['find'] }});
        db.getSiblingDB('admin').createRole({{ role: 'some', privileges: ['carts', 'plain', 'runs'].map(find), roles: [] }});
        db.getSiblingDB('admin').createUser({{ user: 'reader', pwd: '{PASSWORD}', roles: ['some'] }});"
    );
    server.script(&user).await;
    let session = signed_in(&server, "reader").await;
    for (name, risk) in [
        ("carts", Risk::Read),
        ("plain", Risk::Change),
        ("runs", Risk::Change),
    ] {
        let source = format!("db.getSiblingDB('activity').{name}.find().toArray().length");
        let ran = Ran::read(session.run(request(&source)).await.unwrap()).await;
        assert_eq!(ran.value(), &Value::Int32(2), "{name}");
        assert_eq!(ran.started[0].risk, risk, "{name}");
    }
}
