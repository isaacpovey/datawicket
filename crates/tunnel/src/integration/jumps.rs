use datawicket_core::connection::Route;

use super::{
    keys::KeyFile,
    server::{Client, LOCALHOST, SECOND_PORT, Server, USER, assert_echoes},
};
use crate::TunnelError;

/// Goes through the first server to the second, which only it can reach.
fn client(server: &Server, known_hosts: &str) -> Client {
    let client = Client::new(known_hosts);
    client.write_config(&format!(
        "Host *\n IdentityFile {}\n User {USER}\n\
         Host inner\n HostName {LOCALHOST}\n Port {SECOND_PORT}\n ProxyJump {LOCALHOST}:{}\n",
        server.user_key.path.display(),
        server.port
    ));
    client
}

fn inner() -> Route {
    Route::Ssh {
        host: "inner".to_owned(),
        port: 0,
        user: String::new(),
        key: None,
    }
}

fn inner_known_as(key: &KeyFile) -> String {
    format!("[{LOCALHOST}]:{SECOND_PORT} {}", key.public())
}

#[tokio::test(flavor = "multi_thread")]
async fn goes_through_a_jump_host() {
    let server = Server::start().await;
    let known = server.known_as(&server.first_host_key) + &inner_known_as(&server.second_host_key);

    let tunnel = client(&server, &known).open(inner()).await.unwrap();

    assert_echoes(&tunnel).await;
    assert!(server.has_sessions(2).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_host_key_is_refused_at_every_hop() {
    let server = Server::start().await;
    let other = KeyFile::generate("ed25519");
    let changed = [
        server.known_as(&other) + &inner_known_as(&server.second_host_key),
        server.known_as(&server.first_host_key) + &inner_known_as(&other),
    ];
    for known in changed {
        let refused = client(&server, &known).open(inner()).await.err().unwrap();
        assert!(matches!(refused, TunnelError::HostKeyChanged { .. }));
    }
}
