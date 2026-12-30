use std::sync::atomic::Ordering;

use datawicket_core::{
    connection::{Connection, Environment, HostPort, Reader, ReaderSource, SignIn, Tls},
    engine::{EngineError, SpecError},
};
use datawicket_tunnel::TunnelError;

use super::world::{World, agent, direct, eventually, soon, through_ssh};
use crate::connections::ConnectionError;

fn paired(reader: &Connection) -> Connection {
    let mut writer = direct();
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader.id),
        fallback: false,
    });
    writer
}

#[tokio::test]
async fn an_address_shares_credentials_but_has_its_own_tunnel() {
    let world = World::new().await;
    let mut writer = through_ssh();
    let address = HostPort {
        host: "reader.shop.example".to_owned(),
        port: 5433,
    };
    writer.target.reader = Some(Reader {
        source: ReaderSource::Address(address.clone()),
        fallback: false,
    });
    let key = world.save(writer.clone()).await;
    world.open(key).await.unwrap();
    world.open(agent(key.connection)).await.unwrap();
    assert_eq!(world.tunnels.opened.load(Ordering::SeqCst), 2);
    {
        let endpoints = world.server.reached.lock().unwrap();
        assert_eq!(endpoints[0].0, writer);
        assert_eq!(endpoints[1].0, writer.at_reader(&address));
        assert_ne!(endpoints[0].1, endpoints[1].1);
        assert_eq!(endpoints[..2], endpoints[2..]);
    }
    world.tunnels.links.lock().unwrap()[1].cancel();
    eventually(|| world.server.open_sessions() == 0).await;
}

#[tokio::test]
async fn a_saved_reader_keeps_its_own_credentials_and_ends_both_sessions_when_changed() {
    let world = World::new().await;
    let mut reader = through_ssh();
    reader.target.user = Some("reports".to_owned());
    reader.tls = Tls::Verified {
        root_certificate: None,
    };
    reader.target.hosts[0].host = "replica.shop.example".to_owned();
    world.save(reader.clone()).await;
    let key = world.save(paired(&reader)).await;
    let session = world.open(key).await.unwrap();
    assert!(reader.is_same_apart_from_its_place(&world.server.reached.lock().unwrap()[1].0));
    reader.target.hosts[0].host = "other.shop.example".to_owned();
    world.saved().update(reader.clone()).await.unwrap();
    world.open(key).await.unwrap();
    assert!(reader.is_same_apart_from_its_place(&world.server.reached.lock().unwrap()[3].0));
    for client in &world.server.sessions()[..2] {
        soon(client.closed.cancelled()).await;
    }
    assert!(matches!(session.catalog().await, Err(EngineError::Lost)));
    world.saved().delete(reader.id).await.unwrap();
    eventually(|| world.server.open_sessions() == 0).await;
    assert!(matches!(
        world.open(key).await,
        Err(ConnectionError::Store(_))
    ));
}

#[tokio::test]
async fn nested_or_incompatible_readers_are_rejected_before_connecting() {
    for reader in [
        paired(&direct()),
        Connection {
            environment: Environment::Production,
            ..direct()
        },
        {
            let mut reader = direct();
            reader.target.database = Some("other".to_owned());
            reader
        },
    ] {
        let world = World::new().await;
        let writer = paired(&reader);
        world.save(reader).await;
        let key = world.save(writer).await;
        assert!(matches!(
            world.open(key).await,
            Err(ConnectionError::Settings(SpecError::ConflictingOption(_)))
        ));
        assert_eq!(world.server.connects(), 0);
    }
}

#[tokio::test]
async fn the_offline_reader_uses_the_writer_only_when_allowed() {
    for fallback in [true, false] {
        let world = World::new().await;
        let reader = through_ssh();
        world.save(reader.clone()).await;
        let mut writer = paired(&reader);
        writer.target.reader.as_mut().unwrap().fallback = fallback;
        let key = world.save(writer).await;
        *world.tunnels.refusal.lock().unwrap() = Some(TunnelError::Unreachable {
            host: "reader.shop.example".to_owned(),
        });
        let session = world.open(key).await.unwrap();
        if fallback {
            assert!(session.catalog().await.is_ok());
        } else {
            assert!(matches!(
                session.catalog().await,
                Err(EngineError::Unreachable { .. })
            ));
        }
        assert!(
            world
                .connections
                .open_writer(key)
                .await
                .unwrap()
                .catalog()
                .await
                .is_ok()
        );
    }
}

#[tokio::test]
async fn a_reader_missing_its_password_never_falls_back_to_the_writer() {
    let world = World::new().await;
    let reader = Connection {
        sign_in: SignIn::Password,
        ..direct()
    };
    world.save(reader.clone()).await;
    let mut writer = paired(&reader);
    writer.target.reader.as_mut().unwrap().fallback = true;
    let key = world.save(writer).await;
    assert!(matches!(
        world.open(key).await,
        Err(ConnectionError::NoPassword(missing)) if missing == reader.id
    ));
    assert_eq!(world.server.open_sessions(), 0);
}

#[tokio::test]
async fn a_reused_pair_verifies_each_connection_once_per_catalog_request() {
    let world = World::new().await;
    let reader = direct();
    world.save(reader.clone()).await;
    let key = world.save(paired(&reader)).await;
    world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.checks.store(0, Ordering::SeqCst);
    for _ in 0..4 {
        let current = world.open(key).await.unwrap();
        assert!(std::sync::Arc::ptr_eq(&current, &session));
        current.catalog().await.unwrap();
    }
    // The session keeper can finish one startup check alongside the four requests.
    let checks = world.checks.load(Ordering::SeqCst);
    assert!((4 * 3..=5 * 3).contains(&checks), "{checks}");
}
