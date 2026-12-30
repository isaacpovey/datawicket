use std::sync::atomic::Ordering;

use datawicket_aws::{AwsError, ProfileFault};
use datawicket_core::{
    connection::{Connection, SignIn, Tls},
    engine::{EngineError, ServerInfo},
};
use datawicket_secrets::{SavedPassword, Secrets};
use datawicket_tunnel::TunnelError;
use tokio::sync::mpsc;

use super::{
    fake_engine::VERSION,
    world::{World, direct, soon, through_ssh},
};
use crate::connections::{ConnectionError, ConnectionState, ConnectionTest, PassedStep, Step};

const EVERY_STEP: usize = 4;

async fn test(
    world: &World,
    connection: Connection,
    password: Option<&str>,
) -> (Vec<PassedStep>, Result<(), ConnectionError>) {
    let (passed, mut steps) = mpsc::channel(EVERY_STEP);
    let test = ConnectionTest {
        connection,
        password: password.map(Into::into),
        passed,
    };
    let outcome = soon(world.connections.test(test)).await;
    let mut seen = Vec::new();
    while let Some(step) = soon(steps.recv()).await {
        seen.push(step);
    }
    assert_eq!(world.server.open_sessions(), 0);
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 0);
    (seen, outcome)
}

fn signed_in() -> PassedStep {
    PassedStep::SignIn(ServerInfo {
        version: VERSION.to_owned(),
        signed_in_as: None,
    })
}

fn verified(connection: Connection) -> Connection {
    Connection {
        tls: Tls::Verified {
            root_certificate: None,
        },
        ..connection
    }
}

fn with_iam(profile: &str) -> Connection {
    Connection {
        sign_in: SignIn::AwsIam {
            profile: profile.to_owned(),
            region: None,
        },
        ..verified(direct())
    }
}

#[tokio::test]
async fn a_test_reports_each_step_and_leaves_nothing_open() {
    let world = World::new().await;
    let (steps, outcome) = test(&world, direct(), None).await;
    outcome.unwrap();
    assert_eq!(steps, [signed_in()]);

    let (steps, outcome) = test(&world, verified(through_ssh()), None).await;
    outcome.unwrap();
    assert_eq!(
        steps,
        [PassedStep::Tunnel, PassedStep::Certificate, signed_in()]
    );

    let (steps, outcome) = test(&world, with_iam("shop"), None).await;
    outcome.unwrap();
    let session = PassedStep::AwsSession {
        profile: "shop".to_owned(),
        expires_at: None,
    };
    assert_eq!(steps, [session, PassedStep::Certificate, signed_in()]);
}

#[tokio::test]
async fn a_failed_step_is_not_among_those_that_passed() {
    let world = World::new().await;
    let certificate = EngineError::Certificate {
        host: "db.shop.example".to_owned(),
    };
    let unreachable = EngineError::Unreachable {
        host: "db.shop.example".to_owned(),
    };
    let tunnel = PassedStep::Tunnel;
    for (refusal, passed, failed) in [
        (certificate, vec![tunnel.clone()], Step::Certificate),
        (unreachable, vec![tunnel.clone()], Step::SignIn),
        (
            EngineError::SignInRefused,
            vec![tunnel, PassedStep::Certificate],
            Step::SignIn,
        ),
    ] {
        *world.server.refusal.lock().unwrap() = Some(refusal);
        let (steps, outcome) = test(&world, verified(through_ssh()), None).await;
        assert_eq!(steps, passed);
        assert_eq!(outcome.unwrap_err().step(), Some(failed));
    }
}

#[tokio::test]
async fn a_test_uses_the_typed_password_and_never_the_saved_one() {
    let world = World::new().await;
    let connection = Connection {
        sign_in: SignIn::Password,
        ..direct()
    };
    let saved = SavedPassword {
        connection: connection.id,
        password: "saved".into(),
    };
    world.secrets.set(saved).await.unwrap();
    let (_, outcome) = test(&world, connection.clone(), None).await;
    assert!(matches!(outcome, Err(ConnectionError::NoPassword(_))));
    test(&world, connection, Some("typed")).await.1.unwrap();
}

#[tokio::test]
async fn a_tunnel_error_arrives_as_it_is() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let changed = || TunnelError::HostKeyChanged {
        host: "bastion.shop.example".to_owned(),
    };
    *world.tunnels.refusal.lock().unwrap() = Some(changed());
    let Err(ConnectionError::Tunnel(error)) = world.open(key).await else {
        panic!("the tunnel opened");
    };
    assert!(matches!(*error, TunnelError::HostKeyChanged { .. }));

    *world.tunnels.refusal.lock().unwrap() = Some(changed());
    let (steps, outcome) = test(&world, through_ssh(), None).await;
    assert_eq!(steps, []);
    assert_eq!(outcome.unwrap_err().step(), Some(Step::Tunnel));
    world.open(key).await.unwrap();
}

#[tokio::test]
async fn an_expired_aws_session_asks_for_a_sign_in_wherever_it_shows() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let profile = "shop".to_owned();
    let needs_sign_in = || {
        assert!(matches!(
            &*world.connections.state(key).borrow(),
            ConnectionState::NeedsAwsSignIn { profile } if profile == "shop"
        ));
    };

    *world.tunnels.refusal.lock().unwrap() = Some(TunnelError::AwsSessionExpired {
        profile: profile.clone(),
    });
    let error = world.open(key).await.err().unwrap();
    assert_eq!(error.step(), Some(Step::AwsSession));
    needs_sign_in();

    world.open(key).await.unwrap();
    world.connections.close(key);
    *world.server.refusal.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: profile.clone(),
    });
    let error = world.open(key).await.err().unwrap();
    assert_eq!(error.step(), Some(Step::AwsSession));
    needs_sign_in();

    let error = ConnectionError::from(AwsError::SessionExpired { profile });
    assert!(matches!(
        ConnectionState::from(&error),
        ConnectionState::NeedsAwsSignIn { .. }
    ));
}

#[tokio::test]
async fn a_missing_password_region_or_profile_has_its_own_error() {
    let world = World::new().await;
    let no_password = Connection {
        sign_in: SignIn::Password,
        ..direct()
    };
    let no_password = world.save(no_password).await;
    let no_region = world.save(with_iam("no-region")).await;
    let no_profile = world.save(with_iam("missing")).await;
    assert!(matches!(
        world.open(no_password).await,
        Err(ConnectionError::NoPassword(_))
    ));
    assert!(matches!(
        world.open(no_region).await,
        Err(ConnectionError::Aws(AwsError::MissingRegion))
    ));
    assert!(matches!(
        world.open(no_profile).await,
        Err(ConnectionError::Aws(AwsError::Broken {
            fault: ProfileFault::Missing,
            ..
        }))
    ));
}

#[tokio::test]
async fn no_error_or_state_shows_a_password() {
    let world = World::new().await;
    let connection = Connection {
        sign_in: SignIn::Password,
        ..direct()
    };
    let saved = SavedPassword {
        connection: connection.id,
        password: "hunter2".into(),
    };
    world.secrets.set(saved).await.unwrap();
    *world.server.refusal.lock().unwrap() = Some(EngineError::SignInRefused);
    let key = world.save(connection).await;
    let error = world.open(key).await.err().unwrap();
    let state = world.connections.state(key).borrow().clone();
    assert!(!format!("{error:?} {error} {state:?}").contains("hunter2"));
}

#[tokio::test]
async fn a_step_is_reported_before_the_next_one_is_over() {
    let world = World::new().await;
    world.server.answers.send_replace(false);
    let (passed, mut steps) = mpsc::channel(1);
    let test = ConnectionTest {
        connection: through_ssh(),
        password: None,
        passed,
    };
    let watch = async {
        assert_eq!(soon(steps.recv()).await, Some(PassedStep::Tunnel));
        world.server.answers.send_replace(true);
        assert_eq!(soon(steps.recv()).await, Some(signed_in()));
    };
    let (outcome, ()) = tokio::join!(soon(world.connections.test(test)), watch);
    outcome.unwrap();
}
