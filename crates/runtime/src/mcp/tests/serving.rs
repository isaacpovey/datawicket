use datawicket_core::connection::Connection;
use datawicket_store::Agent;
use serde_json::{Value, json};

use super::visitor::{Visitor, query_for};
use crate::{
    broker::{
        AgentAccess, ConsentAnswer, ConsentVerdict, Verdict,
        tests::scene::{ALLOW, ASK, CAREFUL, Scene, unverified},
    },
    connections::tests::world::{direct, eventually, soon},
};

impl Scene {
    /// Where an agent comes that nobody knows.
    pub async fn with_a_stranger() -> Self {
        let mut scene = Self::with(ALLOW).await;
        scene.agent.identity = unverified(7);
        scene
    }

    /// Lets in whoever is waiting.
    pub async fn welcomes(&self) {
        let mut consent = self.broker.consent();
        soon(consent.wait_for(Option::is_some)).await.unwrap();
        let consent = consent.borrow().as_ref().unwrap().id;
        let verdict = ConsentVerdict::Connect {
            connections: vec![self.connection.clone()],
        };
        let answer = ConsentAnswer { consent, verdict };
        self.broker.decide_consent(answer).await.unwrap();
    }

    async fn blocks(&self) {
        let blocked = Agent {
            blocked: true,
            ..self.agent.clone()
        };
        self.save_agent(&blocked).await;
    }

    async fn saves_hidden(&self, name: &str) {
        let hidden = Connection {
            name: name.to_owned(),
            ..direct()
        };
        self.world.save(hidden).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_stranger_sees_the_tools_but_waits_with_its_first_call() {
    let scene = Scene::with_a_stranger().await;
    let mut agent = Visitor::connects(&scene).await;
    let tools = agent.asks(("tools/list", json!({}))).await;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 5);
    assert!(scene.broker.consent().borrow().is_none());

    let waiting = agent.calls(("list_connections", json!({}))).await;
    assert!(!waiting.is_error);
    assert_eq!(waiting.data, Value::Null);
    let call = agent.starts(("list_connections", json!({}))).await;
    scene.welcomes().await;
    let answer = agent.reads().await.unwrap();
    assert_eq!(answer["id"], call);
}

#[tokio::test]
async fn an_agent_finds_its_way_around() {
    let scene = Scene::with(CAREFUL).await;
    let mut agent = Visitor::connects(&scene).await;
    let connections = agent.calls(("list_connections", json!({}))).await;
    let expected = json!({ "connections": [{
        "name": "shop",
        "type": "Fake",
        "environment": "development",
        "read": "allow",
        "change": "ask",
        "high_risk": "ask",
    }] });
    assert_eq!(connections.data, expected);

    let shop = json!({ "connection": "shop" });
    let objects = agent.calls(("list_objects", shop)).await;
    let expected = json!({ "objects": [
        { "name": "shop.orders", "kind": "table", "estimated_rows": 3 },
    ] });
    assert_eq!(objects.data, expected);

    let search = |text: &str| json!({ "connection": "shop", "search": text });
    let found = agent.calls(("list_objects", search("ORD"))).await;
    assert_eq!(found.data, expected);
    let nothing = agent.calls(("list_objects", search("ordres"))).await;
    assert!(!nothing.is_error);
    assert_eq!(nothing.data, json!({ "did_you_mean": "shop.orders" }));

    let orders = |name: &str| json!({ "connection": "shop", "object": name });
    let detail = agent.calls(("describe_object", orders("orders"))).await;
    assert_eq!(detail.data["name"], "shop.orders");
    let unknown = agent.calls(("describe_object", orders("oders"))).await;
    assert!(unknown.is_error);
    assert_eq!(unknown.data, json!({ "did_you_mean": "shop.orders" }));

    let rows = agent.runs("read orders\nrows 3").await;
    assert_eq!(rows.data["results"][0]["rows"], json!([[0], [1], [2]]));
}

/// The names differ in one letter only, so that nothing but the hiding can make a difference.
#[tokio::test]
async fn a_hidden_connection_looks_like_none() {
    let scene = Scene::with(ALLOW).await;
    scene.saves_hidden("ledger").await;
    // Two that share a name look like one when the other is hidden.
    scene.saves_hidden("shop").await;
    let mut agent = Visitor::connects(&scene).await;
    for (tool, more) in [
        ("list_objects", json!({})),
        ("describe_object", json!({ "object": "orders" })),
        (
            "run_query",
            json!({ "query": "read x", "reason": "to look" }),
        ),
    ] {
        let named = |name: &str| {
            let mut arguments = more.clone();
            arguments["connection"] = json!(name);
            (tool, arguments)
        };
        let hidden = agent.calls(named("ledger")).await;
        assert!(hidden.is_error);
        assert_eq!(hidden, agent.calls(named("ledges")).await);
        assert_eq!(hidden.data, Value::Null);
        assert!(!agent.calls(named("shop")).await.is_error);
    }
    let listed = agent.calls(("list_connections", json!({}))).await;
    assert_eq!(listed.data["connections"].as_array().unwrap().len(), 1);
    assert_eq!(listed.data["connections"][0]["name"], "shop");
}

#[tokio::test(start_paused = true)]
async fn an_approved_query_is_fetched_with_its_id() {
    let scene = Scene::with(CAREFUL).await;
    let mut agent = Visitor::connects(&scene).await;
    let pending = agent.runs("change orders\nrows 1").await;
    assert!(!pending.is_error);
    let id = pending.request_id().unwrap().to_owned();
    assert_eq!(agent.result(&id).await, pending);

    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    let done = agent.result(&id).await;
    assert!(!done.is_error);
    assert_eq!(done.data["changes"][0]["affected"], 3);
    assert_eq!(done.data["results"][0]["rows"], json!([[0]]));
}

#[tokio::test(start_paused = true)]
async fn a_refusal_brings_the_note_of_the_person() {
    let scene = Scene::with(ASK).await;
    let mut agent = Visitor::connects(&scene).await;
    let pending = agent.runs("read orders").await;
    let question = scene.question().await;
    let note = Some("ask\nMaria".to_owned());
    scene
        .decide((&question, Verdict::Reject { note }))
        .await
        .unwrap();
    let refused = agent.result(pending.request_id().unwrap()).await;
    assert!(refused.is_error);
    assert_eq!(refused.data, json!({ "note": "ask\nMaria" }));
}

#[tokio::test]
async fn an_unknown_table_comes_with_the_nearest_one_that_may_be_seen() {
    let query = "fail 42P01 14 ordrs";
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let failed = agent.runs(query).await;
    assert_eq!(failed.data["error"]["code"], "42P01");
    assert_eq!(failed.data["error"]["column"], 15);
    assert_eq!(failed.data["did_you_mean"], "shop.orders");

    scene.set_levels(ASK).await;
    let failed = agent.runs(query).await;
    assert_eq!(failed.data["error"]["code"], "42P01");
    assert!(failed.data.get("did_you_mean").is_none());
}

#[tokio::test]
async fn what_runs_stops_when_the_agent_dies() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    agent
        .starts(("run_query", query_for("read orders\nwait\nchange orders")))
        .await;
    scene.sees(&["read orders"]).await;
    agent.dies().await;
    eventually(|| !scene.database.closed_tabs.lock().unwrap().is_empty()).await;
    assert_eq!(scene.database.sent(), ["read orders"]);
}

/// The query arrives together with the end of the connection.
#[tokio::test]
async fn nothing_runs_on_for_an_agent_that_left_at_once() {
    let scene = Scene::with(ALLOW).await;
    for _ in 0..20 {
        let mut agent = Visitor::connects(&scene).await;
        agent
            .starts(("run_query", query_for("read orders\nwait")))
            .await;
        agent.dies().await;
    }
    let every_run_ended = || {
        let runs = scene.database.runs().len();
        runs == scene.database.closed_tabs.lock().unwrap().len()
    };
    eventually(every_run_ended).await;
}

#[tokio::test]
async fn a_query_that_is_taken_back_stops() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let id = agent
        .starts(("run_query", query_for("read orders\nwait")))
        .await;
    scene.sees(&["read orders"]).await;
    let taken_back = json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": id },
    });
    agent.writes(&taken_back.to_string()).await.unwrap();
    eventually(|| !scene.database.closed_tabs.lock().unwrap().is_empty()).await;
    assert!(!agent.calls(("list_connections", json!({}))).await.is_error);
}

/// Such as when too many scripts run. What went wrong can name something of the person's.
#[tokio::test]
async fn trouble_in_the_app_is_told_without_saying_what() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let failed = agent.runs("change orders\ndriver /Users/maria").await;
    assert!(failed.is_error);
    assert_eq!(failed.data["changes"][0]["statement"], "change orders");
    assert!(!failed.text.contains("maria"));
}

#[tokio::test]
async fn a_blocked_agent_is_hung_up_on_at_once() {
    let scene = Scene::with(ALLOW).await;
    scene.blocks().await;
    for access in [AgentAccess::On, AgentAccess::Paused] {
        scene.broker.set_agent_access(access).await.unwrap();
        let mut agent = Visitor::arrives(&scene);
        assert!(soon(agent.reads()).await.is_none(), "{access:?}");
        assert!(scene.broker.consent().borrow().is_none());
    }
}

/// It is told why, once.
#[tokio::test]
async fn an_agent_that_gets_blocked_is_hung_up_on() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    assert!(!agent.runs("read orders").await.is_error);
    scene.blocks().await;
    assert!(agent.runs("read orders").await.is_error);
    assert!(soon(agent.reads()).await.is_none());
}
