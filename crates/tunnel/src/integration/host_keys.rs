use datawicket_core::connection::HostPort;

use super::{
    keys::{KeyFile, ssh_keygen},
    server::{Client, LOCALHOST, Server, assert_echoes},
};
use crate::{HostKey, TunnelError};

fn asked_about(error: TunnelError) -> HostKey {
    let TunnelError::UnknownHost(key) = error else {
        panic!("{error:?}");
    };
    *key
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_host_is_asked_about_once() {
    let server = Server::start().await;
    let client = Client::new("");
    let route = || server.route(Some(&server.user_key));

    let key = asked_about(client.open(route()).await.err().unwrap());
    assert_eq!(key.fingerprint(), server.first_host_key.fingerprint());
    let address = HostPort {
        host: LOCALHOST.to_owned(),
        port: server.port,
    };
    assert_eq!(key.host(), &address);
    // Asking changes nothing by itself.
    asked_about(client.open(route()).await.err().unwrap());

    client.tunnels.trust_host(key).await.unwrap();
    assert_echoes(&client.open(route()).await.unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_host_key_is_refused() {
    let server = Server::start().await;
    let route = || server.route(Some(&server.user_key));
    let before = Client::new("");
    let shown = asked_about(before.open(route()).await.err().unwrap());

    for kind in ["ed25519", "ecdsa"] {
        let client = Client::new(&server.known_as(&KeyFile::generate(kind)));
        let recorded = std::fs::read(client.known_hosts()).unwrap();

        let opened = client.open(route()).await.err().unwrap();
        assert!(matches!(opened, TunnelError::HostKeyChanged { .. }));
        let trusted = client.tunnels.trust_host(shown.clone()).await.unwrap_err();
        assert!(matches!(trusted, TunnelError::HostKeyChanged { .. }));

        assert_eq!(std::fs::read(client.known_hosts()).unwrap(), recorded);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hashed_host_names_are_recognised() {
    let server = Server::start().await;
    let route = || server.route(Some(&server.user_key));
    let hashed = |key: &KeyFile| {
        let client = Client::new(&server.known_as(key));
        ssh_keygen(&["-q", "-H"], &client.known_hosts());
        let text = std::fs::read_to_string(client.known_hosts()).unwrap();
        assert!(!text.contains(LOCALHOST));
        client
    };

    let same = hashed(&server.first_host_key).open(route()).await;
    assert_echoes(&same.unwrap()).await;
    let changed = hashed(&KeyFile::generate("ed25519")).open(route()).await;
    assert!(matches!(
        changed.err(),
        Some(TunnelError::HostKeyChanged { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_key_alias_replaces_the_address() {
    let server = Server::start().await;
    let route = || server.route(Some(&server.user_key));
    let other = KeyFile::generate("ed25519");
    let client = Client::new(&server.known_as(&other));
    client.write_config("HostKeyAlias shop");

    let key = asked_about(client.open(route()).await.err().unwrap());
    client.tunnels.trust_host(key).await.unwrap();
    assert_echoes(&client.open(route()).await.unwrap()).await;
    let recorded = std::fs::read_to_string(client.known_hosts()).unwrap();
    assert!(recorded.lines().any(|line| line.starts_with("shop ")));

    let changed = Client::new(&format!("shop {}", other.public()));
    changed.write_config("HostKeyAlias shop");
    let refused = changed.open(route()).await.err().unwrap();
    assert!(matches!(refused, TunnelError::HostKeyChanged { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_key_in_another_known_hosts_file_is_refused() {
    let server = Server::start().await;
    let route = || server.route(Some(&server.user_key));
    let client = Client::new("");
    client.write_config("UserKnownHostsFile /dev/null ~/.ssh/shop");
    let shop = client.home.path().join(".ssh/shop");
    let key = asked_about(client.open(route()).await.err().unwrap());

    let other = KeyFile::generate("ed25519");
    std::fs::write(&shop, server.known_as(&other)).unwrap();
    let refused = client.open(route()).await.err().unwrap();
    assert!(matches!(refused, TunnelError::HostKeyChanged { .. }));

    std::fs::remove_file(&shop).unwrap();
    client.tunnels.trust_host(key).await.unwrap();
    assert!(!shop.exists());
    assert_echoes(&client.open(route()).await.unwrap()).await;
}
