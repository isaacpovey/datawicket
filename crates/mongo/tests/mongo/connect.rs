use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, SignIn, Target},
    engine::{ConnectRequest, Engine, EngineError},
};
use datawicket_mongo::MongoEngine;
use tokio::net::TcpListener;

use crate::support::{Password, direct, host, request, ssh, target};

async fn refusal(request: ConnectRequest) -> EngineError {
    match MongoEngine::default().connect(request).await {
        Ok(_) => panic!("connected"),
        Err(error) => error,
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_is_given_up_on() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let started = tokio::time::Instant::now();
    let error = refusal(request(direct(target(vec![host("127.0.0.1", port)])))).await;
    assert_eq!(
        error,
        EngineError::Unreachable {
            host: "127.0.0.1".to_owned()
        }
    );
    assert_eq!(started.elapsed().as_secs(), 15);
}

#[tokio::test(start_paused = true)]
async fn a_failure_names_the_real_host_and_not_the_tunnel() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tunnelled = Connection {
        route: ssh(),
        ..direct(target(vec![host("db.activity.example", 27017)]))
    };
    let error = refusal(ConnectRequest {
        dial: silent.local_addr().ok(),
        ..request(tunnelled)
    })
    .await;
    assert_eq!(
        error,
        EngineError::Unreachable {
            host: "db.activity.example".to_owned()
        }
    );
}

#[tokio::test]
async fn an_ssh_connection_without_its_tunnel_is_never_dialled() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let connection = Connection {
        route: ssh(),
        ..direct(target(vec![host("127.0.0.1", port)]))
    };
    let error = refusal(request(connection)).await;
    assert!(matches!(error, EngineError::Unsupported(_)));
    let dialled = tokio::time::timeout(std::time::Duration::ZERO, listener.accept()).await;
    assert!(dialled.is_err());
}

#[tokio::test]
async fn a_connection_edited_outside_the_app_is_checked_again() {
    let error = refusal(request(direct(target(vec![])))).await;
    assert!(matches!(error, EngineError::Unsupported(_)));
}

#[tokio::test]
async fn a_missing_password_is_passed_on() {
    let connection = Connection {
        sign_in: SignIn::Password,
        ..direct(Target {
            user: Some("reader".to_owned()),
            ..target(vec![host("127.0.0.1", 1)])
        })
    };
    let error = refusal(ConnectRequest {
        credentials: Arc::new(Password(None)),
        ..request(connection)
    })
    .await;
    assert_eq!(error, EngineError::SignInRefused);
}
