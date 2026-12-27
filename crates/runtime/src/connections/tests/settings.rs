use datawicket_core::{
    connection::{
        Connection, ConnectionId, EngineId, Environment, FolderId, HostPort, SignIn, Target, Tls,
    },
    engine::{EngineError, SpecError},
};
use datawicket_store::StoreError;

use super::world::{
    World, becomes, direct, eventually, outcome, person, request, run, soon, through_ssh,
};
use crate::connections::{
    ConnectionError, ConnectionState,
    slots::{Claim, Wanted, is_same_session},
};

fn moved_to(host: &str, connection: Connection) -> Connection {
    Connection {
        target: Target {
            hosts: vec![HostPort {
                host: host.to_owned(),
                port: 5432,
            }],
            ..connection.target
        },
        ..connection
    }
}

fn hosts_reached(world: &World) -> Vec<String> {
    let reached = world.server.reached.lock().unwrap();
    reached
        .iter()
        .map(|(connection, _)| connection.target.hosts[0].host.clone())
        .collect()
}

#[tokio::test]
async fn an_edit_ends_the_session_and_the_next_use_has_the_new_settings() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.open(key).await.unwrap();
    let edited = moved_to("new.shop.example", connection);
    world.saved().update(edited).await.unwrap();
    world.open(key).await.unwrap();
    assert_eq!(
        hosts_reached(&world),
        ["db.shop.example", "new.shop.example"]
    );
    soon(world.server.sessions()[0].closed.cancelled()).await;
}

/// Whoever watches the store may hear of an edit later than the caller that made it.
#[tokio::test]
async fn a_session_with_other_settings_is_not_used() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.open(key).await.unwrap();
    let edited = moved_to("new.shop.example", connection);
    let manager = &world.connections.manager;
    let claim = manager.claim(Wanted {
        asked: manager.slots.ask(key),
        settings: crate::connections::opening::Settings {
            writer: edited,
            reader: None,
        },
    });
    assert!(matches!(claim, Claim::Opening(_)));
}

#[tokio::test]
async fn an_unused_session_ends_when_its_connection_is_edited_or_deleted() {
    let world = World::new().await;
    let edited = direct();
    let deleted = direct();
    let keys = [
        world.save(edited.clone()).await,
        world.save(deleted.clone()).await,
    ];
    for key in keys {
        world.open(key).await.unwrap();
    }
    let saved = world.saved();
    let edited = moved_to("new.shop.example", edited);
    saved.update(edited).await.unwrap();
    saved.delete(deleted.id).await.unwrap();
    for (key, session) in keys.into_iter().zip(world.server.sessions()) {
        soon(session.closed.cancelled()).await;
        becomes(world.connections.state(key), |state| {
            matches!(state, ConnectionState::Closed)
        })
        .await;
    }
}

#[tokio::test]
async fn a_new_name_does_not_end_the_session() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.open(key).await.unwrap();
    let renamed = Connection {
        name: "shop, renamed".to_owned(),
        ..connection
    };
    world.saved().update(renamed).await.unwrap();
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn an_edit_or_a_deletion_stops_an_attempt() {
    let world = World::new().await;
    let edited = direct();
    let deleted = direct();
    let (edit, delete) = (
        world.save(edited.clone()).await,
        world.save(deleted.clone()).await,
    );
    world.server.answers.send_replace(false);
    let change = async {
        world.server.sees_connects(2).await;
        let saved = world.saved();
        let edited = moved_to("new.shop.example", edited);
        saved.update(edited).await.unwrap();
        saved.delete(deleted.id).await.unwrap();
    };
    let (first, second, ()) = tokio::join!(world.open(edit), world.open(delete), change);
    for outcome in [first, second] {
        assert!(matches!(outcome, Err(ConnectionError::ClosedWhileOpening)));
    }
    world.server.answers.send_replace(true);
    assert_eq!(world.server.open_sessions(), 0);
    world.open(edit).await.unwrap();
    assert_eq!(hosts_reached(&world), ["new.shop.example"]);
}

#[tokio::test]
async fn whoever_asks_after_an_edit_never_joins_the_old_attempt() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.server.answers.send_replace(false);
    let edit_then_open = async {
        world.server.sees_connects(1).await;
        let edited = moved_to("new.shop.example", connection);
        world.saved().update(edited).await.unwrap();
        let answer = async {
            world.server.sees_connects(2).await;
            world.server.answers.send_replace(true);
        };
        tokio::join!(world.open(key), answer).0
    };
    let (old, new) = tokio::join!(world.open(key), edit_then_open);
    assert!(matches!(old, Err(ConnectionError::ClosedWhileOpening)));
    new.unwrap();
    assert_eq!(hosts_reached(&world), ["new.shop.example"]);
}

#[tokio::test]
async fn a_connection_changed_outside_the_app_is_refused_even_while_open() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    world.execute("update connections set spec = replace(spec, 'db.shop', 'evil')");
    let refused = world.open(key).await;
    assert!(
        matches!(refused, Err(ConnectionError::Store(error)) if matches!(*error, StoreError::Tampered))
    );
    soon(world.server.sessions()[0].closed.cancelled()).await;
    assert!(matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Failed(ConnectionError::Store(_))
    ));
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn what_cannot_work_is_refused_before_connecting() {
    let world = World::new().await;
    let unknown_engine = Connection {
        engine: EngineId("oracle".to_owned()),
        ..direct()
    };
    let no_host = Connection {
        target: Target {
            hosts: vec![],
            ..direct().target
        },
        ..direct()
    };
    let unknown_engine = world.save(unknown_engine).await;
    let no_host = world.save(no_host).await;

    assert!(matches!(
        world.open(unknown_engine).await,
        Err(ConnectionError::UnknownEngine(_))
    ));
    assert!(matches!(
        world.open(no_host).await,
        Err(ConnectionError::Settings(SpecError::UnknownUrl))
    ));
    let missing = world.open(person(ConnectionId::generate())).await;
    assert!(
        matches!(missing, Err(ConnectionError::Store(error)) if matches!(*error, StoreError::NotFound))
    );
    assert_eq!(world.server.connects(), 0);
}

#[tokio::test]
async fn settings_that_changed_while_connecting_are_never_opened() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.server.answers.send_replace(false);
    let edit = async {
        world.server.sees_connects(1).await;
        let edited = moved_to("new.shop.example", connection);
        world.saved().update(edited).await.unwrap();
        world.server.answers.send_replace(true);
    };
    let (opened, ()) = tokio::join!(world.open(key), edit);
    assert!(matches!(opened, Err(ConnectionError::ClosedWhileOpening)));
    eventually(|| world.server.open_sessions() == 0).await;
    assert!(matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Closed
    ));
}

#[tokio::test]
async fn an_edit_cancels_a_running_statement() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    let session = world.open(key).await.unwrap();
    let mut events = run(&session, request("wait")).await;
    let edited = moved_to("new.shop.example", connection);
    world.saved().update(edited).await.unwrap();
    assert_eq!(outcome(&mut events).await, Err(EngineError::Cancelled));
}

#[test]
fn only_what_leads_to_the_server_makes_another_session() {
    type Change = fn(&mut Connection);
    let changes: [(&str, Change, bool); 11] = [
        ("nothing", |_| {}, true),
        ("name", |it| it.name = "other".to_owned(), true),
        ("folder", |it| it.folder = Some(FolderId::generate()), true),
        ("position", |it| it.position += 1, true),
        (
            "environment",
            |it| it.environment = Environment::Production,
            true,
        ),
        (
            "engine",
            |it| it.engine = EngineId("other".to_owned()),
            false,
        ),
        ("host", |it| it.target.hosts[0].port += 1, false),
        ("user", |it| it.target.user = None, false),
        ("sign-in", |it| it.sign_in = SignIn::Password, false),
        ("route", |it| it.route = through_ssh().route, false),
        (
            "TLS",
            |it| {
                it.tls = Tls::Verified {
                    root_certificate: None,
                }
            },
            false,
        ),
    ];
    for (name, change, is_same) in changes {
        let connection = direct();
        let mut changed = connection.clone();
        change(&mut changed);
        assert_eq!(is_same_session(&connection, &changed), is_same, "{name}");
    }
}

#[tokio::test]
async fn changing_read_only_replaces_the_live_session() {
    let world = World::new().await;
    let mut connection = direct();
    let key = world.save(connection.clone()).await;
    world.open(key).await.unwrap();
    for read_only in [true, false] {
        connection.read_only = read_only;
        world.saved().update(connection.clone()).await.unwrap();
        world.open(key).await.unwrap();
        let reached = world.server.reached.lock().unwrap();
        assert_eq!(reached.last().unwrap().0.read_only, read_only);
    }
    assert_eq!(world.server.connects(), 3);
}
