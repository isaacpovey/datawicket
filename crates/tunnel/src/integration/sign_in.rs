use datawicket_core::connection::Route;
use secrecy::SecretString;

use super::{
    keys::{Agent, KeyFile},
    server::{Client, LOCALHOST, Server, USER, assert_echoes},
};
use crate::{TunnelError, UnlockKey};

#[tokio::test(flavor = "multi_thread")]
async fn signs_in_with_an_agent_key() {
    let server = Server::start().await;
    let other = KeyFile::generate("ed25519");
    let agent = Agent::holding(&[&other, &server.user_key]).await;
    let known = server.known_as(&server.first_host_key);
    let client = Client::with_agent(&known, Some(agent.socket.clone()));

    let tunnel = client.open(server.route(None)).await.unwrap();

    assert_echoes(&tunnel).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaves_the_key_file_alone_when_the_agent_will_do() {
    let server = Server::start().await;
    let agent = Agent::holding(&[&server.user_key]).await;
    let known = server.known_as(&server.first_host_key);
    let client = Client::with_agent(&known, Some(agent.socket.clone()));
    let locked = KeyFile::generate_protected("ed25519", "correct horse");

    let tunnel = client.open(server.route(Some(&locked))).await.unwrap();

    assert_echoes(&tunnel).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tries_the_key_file_after_an_agent_with_many_keys() {
    let server = Server::start().await;
    let others: Vec<_> = (0..8).map(|_| KeyFile::generate("ed25519")).collect();
    let agent = Agent::holding(&others.iter().collect::<Vec<_>>()).await;
    let known = server.known_as(&server.first_host_key);
    let client = Client::with_agent(&known, Some(agent.socket.clone()));

    let tunnel = client.open(server.route(Some(&server.user_key))).await;

    assert_echoes(&tunnel.unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn signs_in_with_each_kind_of_key_file() {
    for kind in ["ed25519", "ecdsa", "rsa"] {
        let server = Server::start_accepting(KeyFile::generate(kind)).await;
        let client = Client::new(&server.known_as(&server.first_host_key));

        let tunnel = client.open(server.route(Some(&server.user_key))).await;

        assert_echoes(&tunnel.unwrap()).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_a_passphrase_once() {
    let key = KeyFile::generate_protected("ed25519", "correct horse");
    let server = Server::start_accepting(key).await;
    let client = Client::new(&server.known_as(&server.first_host_key));
    let route = || server.route(Some(&server.user_key));
    let unlock = |passphrase: &str| {
        client.tunnels.unlock_key(UnlockKey {
            key: server.user_key.path.clone(),
            passphrase: SecretString::from(passphrase),
        })
    };

    let locked = client.open(route()).await.err().unwrap();
    assert!(matches!(locked, TunnelError::KeyNeedsPassphrase { .. }));
    let wrong = unlock("battery staple").await.unwrap_err();
    assert!(matches!(wrong, TunnelError::WrongPassphrase { .. }));
    let still_locked = client.open(route()).await.err().unwrap();
    assert!(matches!(
        still_locked,
        TunnelError::KeyNeedsPassphrase { .. }
    ));

    unlock("correct horse").await.unwrap();
    assert_echoes(&client.open(route()).await.unwrap()).await;
    assert_echoes(&client.open(route()).await.unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_a_refused_key() {
    let server = Server::start().await;
    let client = Client::new(&server.known_as(&server.first_host_key));
    let other = KeyFile::generate("ed25519");

    let refused = client.open(server.route(Some(&other))).await.err().unwrap();

    assert!(matches!(refused, TunnelError::SignInRefused { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_the_details_from_the_ssh_config() {
    let server = Server::start().await;
    let client = Client::new(&server.known_as(&server.first_host_key));
    client.write_config(&format!(
        "Host bastion\n HostName {LOCALHOST}\n Port {}\n User {USER}\n IdentityFile {}\n",
        server.port,
        server.user_key.path.display()
    ));
    let alias = Route::Ssh {
        host: "bastion".to_owned(),
        port: 0,
        user: String::new(),
        key: None,
    };

    assert_echoes(&client.open(alias).await.unwrap()).await;
}
