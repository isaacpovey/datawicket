//! What an agent cannot make the app keep, or wait for.

use std::time::Duration;

use rmcp::{model::JsonRpcMessage, transport::Transport};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWriteExt, duplex},
    time::{Instant, sleep, timeout},
};

use super::visitor::{Reply, Visitor, query_for};
use crate::{
    broker::tests::scene::{ALLOW, Scene},
    connections::tests::world::soon,
    mcp::transport::{AgentTransport, HangUp},
};

/// The clock is paused, so only the timer's own steps can make a difference.
fn is_about((took, expected): (Duration, u64)) -> bool {
    took.abs_diff(Duration::from_secs(expected)) < Duration::from_secs(1)
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_says_nothing_is_hung_up_on() {
    let scene = Scene::with(ALLOW).await;
    let began = Instant::now();
    let mut silent = Visitor::arrives(&scene);
    assert!(silent.reads().await.is_none());
    assert!(is_about((began.elapsed(), 60)));

    let mut quiet = Visitor::connects(&scene).await;
    sleep(Duration::from_hours(10)).await;
    assert!(!quiet.calls(("list_connections", json!({}))).await.is_error);
}

/// What cannot be read is not a first message.
#[tokio::test(start_paused = true)]
async fn an_agent_that_says_nothing_of_use_is_hung_up_on() {
    let scene = Scene::with(ALLOW).await;
    for line in ["", "{ not json"] {
        let began = Instant::now();
        let mut agent = Visitor::arrives(&scene);
        agent.writes(line).await.unwrap();
        let hung_up = timeout(Duration::from_hours(1), agent.reads()).await;
        assert!(hung_up.unwrap().is_none(), "{line}");
        assert!(is_about((began.elapsed(), 60)));
    }
}

/// Even one that goes on with it, a little at a time.
#[tokio::test(start_paused = true)]
async fn a_message_that_never_ends_is_given_up_on() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    sleep(Duration::from_hours(1)).await;
    let began = Instant::now();
    // Two minutes of it.
    for _ in 0..1200 {
        if agent.write.write_all(b"x").await.is_err() {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert!(is_about((began.elapsed(), 60)));
}

/// The time counts for each message, also when one comes together with the end of another.
#[tokio::test(start_paused = true)]
async fn slow_messages_are_waited_for() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let ping = |id: u64| json!({ "jsonrpc": "2.0", "id": id, "method": "ping" }).to_string();
    let (start, mut rest) = (&ping(1)[..10], ping(1)[10..].to_owned());
    agent.write.write_all(start.as_bytes()).await.unwrap();
    for id in 2..5 {
        sleep(Duration::from_secs(40)).await;
        let next = ping(id);
        let both = format!("{rest}\n{}", &next[..10]);
        agent.write.write_all(both.as_bytes()).await.unwrap();
        assert_eq!(agent.reads().await.unwrap()["id"], id - 1);
        rest = next[10..].to_owned();
    }
}

/// Its answers must not pile up either.
#[tokio::test(start_paused = true)]
async fn an_agent_that_does_not_read_is_hung_up_on() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let message = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" }).to_string();
    // It fails once nobody listens.
    while agent.writes(&message).await.is_ok() {}
    agent.serving.await.unwrap();
}

/// The one answer is longer than what the pipe holds, so writing it blocks.
#[tokio::test(start_paused = true)]
async fn one_answer_that_is_not_taken_is_given_up_on() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let query = format!("read orders\n{}", "rows 200\n".repeat(200));
    agent.starts(("run_query", query_for(&query))).await;
    scene.sees(&["read orders"]).await;
    let began = Instant::now();
    agent.serving.await.unwrap();
    assert!(is_about((began.elapsed(), 30)), "{:?}", began.elapsed());
}

/// rmcp keeps them for as long as the agent is connected.
#[tokio::test]
async fn long_ids_and_tokens_end_the_connection() {
    let scene = Scene::with(ALLOW).await;
    let (short, long) = (json!("x".repeat(256)), json!("x".repeat(257)));
    let with_id = |id: &Value| json!({ "jsonrpc": "2.0", "id": id, "method": "ping" });
    let with_token = |(method, token): (&str, &Value)| {
        let params = json!({ "name": "list_connections", "_meta": { "progressToken": token } });
        json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params })
    };
    for (message, is_answered) in [
        (with_id(&short), true),
        (with_id(&long), false),
        (with_token(("tools/call", &short)), true),
        (with_token(("tools/call", &long)), false),
        (with_token(("tools/list", &long)), false),
        (with_token(("ping", &long)), false),
        (with_token(("no/such", &long)), false),
    ] {
        let mut agent = Visitor::connects(&scene).await;
        agent.writes(&message.to_string()).await.unwrap();
        assert_eq!(agent.reads().await.is_some(), is_answered);
    }
}

#[tokio::test]
async fn why_a_call_is_taken_back_is_not_kept() {
    let (mut agent, app) = duplex(1024);
    let mut transport = AgentTransport::new((app, HangUp::default()));
    let taken_back = json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": 1, "reason": "no longer needed" },
    });
    let line = format!("{taken_back}\n");
    agent.write_all(line.as_bytes()).await.unwrap();
    let Some(JsonRpcMessage::Notification(told)) = transport.receive().await else {
        panic!("it was not read")
    };
    let told = serde_json::to_value(told.notification).unwrap();
    assert_eq!(told["params"], json!({ "requestId": 1 }));
}

#[tokio::test]
async fn an_unknown_method_is_not_repeated() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let refused = agent.asks((&"x".repeat(100_000), json!({}))).await;
    assert_eq!(refused["error"]["code"], -32601);
    assert!(refused.to_string().len() < 200);
}

/// rmcp repeats these too.
#[tokio::test]
async fn what_was_not_understood_is_not_repeated() {
    let scene = Scene::with(ALLOW).await;
    let long = "x".repeat(100_000);
    for params in [
        json!({ "name": "list_connections", "arguments": long }),
        json!({
            "name": "list_connections",
            "_meta": { "io.modelcontextprotocol/protocolVersion": long },
        }),
    ] {
        let mut agent = Visitor::connects(&scene).await;
        let refused = agent.asks(("tools/call", params)).await;
        assert!(refused["error"]["code"].is_i64());
        assert!(refused.to_string().len() < 2000);
    }
}

/// A short list can need a thousand times its length in memory.
#[tokio::test]
async fn a_message_with_too_much_in_it_ends_the_connection() {
    let scene = Scene::with(ALLOW).await;
    let ping = |extra: &str| {
        format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"ping","params":{{"_meta":{{"x":{extra}}}}}}}"#
        )
    };
    let quoted = |text: String| ping(&Value::String(text).to_string());
    let list = |length: usize| ping(&format!("[{}0]", "0,".repeat(length)));
    for (message, is_answered) in [
        (list(900), true),
        (list(1000), false),
        (ping(&"[".repeat(1000)), false),
        (ping(&format!("[{}0]", "{},".repeat(500))), false),
        (quoted("[{,".repeat(10_000)), true),
        (quoted("\\\",[".repeat(10_000)), true),
        (quoted("x".repeat(6 * 1024 * 1024)), true),
        (quoted("x".repeat(7 * 1024 * 1024)), false),
    ] {
        let mut agent = Visitor::connects(&scene).await;
        // It fails when the app hung up before the end.
        agent.writes(&message).await.ok();
        let answer = soon(agent.reads()).await;
        assert_eq!(answer.is_some(), is_answered, "{:.99}", message);
    }
}

/// rmcp keeps it for as long as the agent is connected.
#[tokio::test]
async fn a_long_hello_ends_the_connection() {
    let scene = Scene::with(ALLOW).await;
    for (length, is_first, is_answered) in [
        (60_000, true, true),
        (70_000, true, false),
        (70_000, false, false),
    ] {
        let mut agent = Visitor::arrives(&scene);
        if !is_first {
            agent.asks(("ping", json!({}))).await;
        }
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "x".repeat(length), "version": "1" },
        });
        agent.sends(("initialize", hello)).await;
        assert_eq!(soon(agent.reads()).await.is_some(), is_answered);
    }
}

#[tokio::test]
async fn nonsense_does_not_end_the_connection() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    agent.writes("{ not json").await.unwrap();
    let wrong = agent
        .calls(("run_query", json!({ "sql": "select 1" })))
        .await;
    assert!(wrong.is_error);
    assert!(!agent.calls(("list_connections", json!({}))).await.is_error);
}

/// The most that the broker takes, written so that JSON makes it as long as it can.
#[tokio::test]
async fn the_longest_query_gets_through() {
    let scene = Scene::with(ALLOW).await;
    let mut agent = Visitor::connects(&scene).await;
    let longest = format!("read {}", "\u{1}".repeat(1024 * 1024 - 5));
    assert!(!agent.runs(&longest).await.is_error);
    assert!(agent.runs(&format!("{longest}x")).await.is_error);
}

/// The call that waits for the person goes on to run the query.
#[tokio::test(start_paused = true)]
async fn a_whole_call_answers_within_the_time() {
    let scene = Scene::with_a_stranger().await;
    let mut agent = Visitor::connects(&scene).await;
    let began = Instant::now();
    agent
        .starts(("run_query", query_for("read orders\nwait")))
        .await;
    sleep(Duration::from_secs(40)).await;
    scene.welcomes().await;
    let answer = agent.reads().await.unwrap();
    assert!(is_about((began.elapsed(), 50)));
    assert!(Reply::from(&answer["result"]).request_id().is_some());
}

/// A database that is slow to list what it has.
#[tokio::test(start_paused = true)]
async fn looking_around_answers_within_the_time_too() {
    let scene = Scene::with_a_stranger().await;
    let mut agent = Visitor::connects(&scene).await;
    scene.database.answers.send_replace(false);
    let orders = json!({ "connection": "shop", "object": "orders" });
    let began = Instant::now();
    agent.starts(("describe_object", orders)).await;
    sleep(Duration::from_secs(40)).await;
    scene.welcomes().await;
    let answer = agent.reads().await.unwrap();
    assert!(is_about((began.elapsed(), 50)));
    assert!(Reply::from(&answer["result"]).is_error);
}
