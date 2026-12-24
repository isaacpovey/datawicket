use std::{fs::Permissions, os::unix::fs::PermissionsExt, sync::Arc};

use datawicket_link::{DevelopmentLink, LinkServer, TrustedBridge};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};
use tokio_util::sync::CancellationToken;

use crate::{
    broker::tests::{
        database::FakeEngine,
        scene::{CAREFUL, Scene},
    },
    connections::{EngineRegistry, tests::world::soon},
    mcp::{McpServer, serve_agents},
};

/// This process stands in for the bridge, and whoever started it for the agent.
#[tokio::test]
async fn whoever_is_connected_is_hung_up_on_when_the_app_quits() {
    let scene = Scene::with(CAREFUL).await;
    let folder = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let link = LinkServer::bind_for_development(DevelopmentLink {
        folder: folder.path(),
        trusted: TrustedBridge::AtPath(std::env::current_exe().unwrap()),
    })
    .unwrap();
    let server = McpServer {
        broker: scene.broker.clone(),
        engines: EngineRegistry::new(vec![Arc::new(FakeEngine(Arc::clone(&scene.database)))]),
    };
    let stop = CancellationToken::new();
    let serving = tokio::spawn(serve_agents((link, server, stop.clone())));

    let socket = folder.path().join("datawicket.sock");
    let mut agent = BufReader::new(UnixStream::connect(socket).await.unwrap());
    let ping = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
    agent.write_all(ping).await.unwrap();
    let mut answer = String::new();
    soon(agent.read_line(&mut answer)).await.unwrap();
    assert!(answer.contains("\"id\":1"));

    stop.cancel();
    soon(serving).await.unwrap();
    answer.clear();
    assert_eq!(soon(agent.read_line(&mut answer)).await.unwrap(), 0);
}
