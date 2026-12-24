//! An agent that writes MCP by hand, so that it can also get it wrong.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
        duplex, split,
    },
    task::JoinHandle,
};

use crate::{
    broker::tests::{
        database::FakeEngine,
        scene::{Scene, caller},
    },
    connections::EngineRegistry,
    connections::tests::world::soon,
    mcp::McpServer,
};

/// What a call was answered with.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub is_error: bool,
    pub text: String,
    /// Null when there is none.
    pub data: Value,
}

impl From<&Value> for Reply {
    fn from(result: &Value) -> Self {
        let text = result["content"][0]["text"].as_str().unwrap();
        let (words, data) = text.rsplit_once('\n').unwrap_or((text, ""));
        let data = match words.is_empty() || !data.starts_with('{') {
            true => Value::Null,
            false => serde_json::from_str(data).unwrap(),
        };
        Self {
            is_error: result["isError"].as_bool().unwrap(),
            text: text.to_owned(),
            data,
        }
    }
}

impl Reply {
    pub fn words(&self) -> &str {
        self.text.lines().next().unwrap()
    }

    pub fn request_id(&self) -> Option<&str> {
        let (_, id) = self.text.split_once("request_id: ")?;
        Some(id)
    }
}

pub struct Visitor {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    pub write: WriteHalf<DuplexStream>,
    pub serving: JoinHandle<()>,
    sent: u64,
}

impl Visitor {
    /// Connected, and has said nothing.
    pub fn arrives(scene: &Scene) -> Self {
        let engine = Arc::new(FakeEngine(Arc::clone(&scene.database)));
        let server = McpServer {
            broker: scene.broker.clone(),
            engines: EngineRegistry::new(vec![engine]),
        };
        let (ours, theirs) = duplex(64 * 1024);
        let caller = caller(&scene.agent.identity);
        let serving = tokio::spawn(async move { server.serve((caller, theirs)).await });
        let (read, write) = split(ours);
        Self {
            lines: BufReader::new(read).lines(),
            write,
            serving,
            sent: 0,
        }
    }

    pub async fn connects(scene: &Scene) -> Self {
        let mut visitor = Self::arrives(scene);
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "visitor", "version": "1" },
        });
        let answer = visitor.asks(("initialize", hello)).await;
        assert!(answer["result"]["capabilities"]["tools"].is_object());
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        visitor.writes(&ready.to_string()).await.unwrap();
        visitor
    }

    pub async fn writes(&mut self, line: &str) -> std::io::Result<()> {
        self.write.write_all(line.as_bytes()).await?;
        self.write.write_all(b"\n").await
    }

    /// Gives its id and does not wait for the answer.
    pub async fn sends(&mut self, (method, params): (&str, Value)) -> u64 {
        self.sent += 1;
        let id = self.sent;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.writes(&message.to_string()).await.unwrap();
        id
    }

    pub async fn starts(&mut self, (tool, arguments): (&str, Value)) -> u64 {
        let params = json!({ "name": tool, "arguments": arguments });
        self.sends(("tools/call", params)).await
    }

    /// `None` when the app hung up.
    pub async fn reads(&mut self) -> Option<Value> {
        let line = self.lines.next_line().await.unwrap()?;
        Some(serde_json::from_str(&line).unwrap())
    }

    pub async fn asks(&mut self, request: (&str, Value)) -> Value {
        let id = self.sends(request).await;
        let answer = soon(self.reads()).await.unwrap();
        assert_eq!(answer["id"], id);
        answer
    }

    pub async fn calls(&mut self, call: (&str, Value)) -> Reply {
        let id = self.starts(call).await;
        // With a paused clock, the 50 seconds pass at once.
        let answer = self.reads().await.unwrap();
        assert_eq!(answer["id"], id);
        Reply::from(&answer["result"])
    }

    pub async fn runs(&mut self, query: &str) -> Reply {
        self.calls(("run_query", query_for(query))).await
    }

    pub async fn result(&mut self, id: &str) -> Reply {
        self.calls(("get_result", json!({ "request_id": id })))
            .await
    }

    /// Its program ended.
    pub async fn dies(self) {
        let Self {
            lines,
            write,
            serving,
            ..
        } = self;
        drop((lines, write));
        soon(serving).await.unwrap();
    }
}

pub fn query_for(query: &str) -> Value {
    json!({ "connection": "shop", "query": query, "reason": "to answer a question" })
}
