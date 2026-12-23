use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, Target},
    engine::{AwsKeys, ConnectRequest, Credentials, Engine, EngineError, Session},
};
use datawicket_mongo::MongoEngine;
use secrecy::SecretString;

use crate::{
    aws_server::{AwsServer, SIGNED_IN_AS},
    support::{APPLICATION, direct, iam, request, target},
};

/// Gives out a new key every time.
#[derive(Default)]
struct NewKeys(AtomicUsize);

#[async_trait]
impl Credentials for NewKeys {
    async fn password(&self) -> Result<SecretString, EngineError> {
        panic!("asked for a password");
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        let number = self.0.fetch_add(1, Ordering::SeqCst);
        Ok(AwsKeys {
            access_key_id: format!("key-{number}"),
            secret_access_key: "test-secret".into(),
            session_token: Some("test-token".into()),
            expires_at: None,
        })
    }
}

fn expired() -> EngineError {
    EngineError::AwsSessionExpired {
        profile: "activity".to_owned(),
    }
}

struct NoSession;

#[async_trait]
impl Credentials for NoSession {
    async fn password(&self) -> Result<SecretString, EngineError> {
        panic!("asked for a password");
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(expired())
    }
}

async fn connect(
    server: &AwsServer,
    credentials: Arc<dyn Credentials>,
) -> Result<Arc<dyn Session>, EngineError> {
    let connection = Connection {
        sign_in: iam(),
        tls: server.trusted(),
        ..direct(Target {
            options: vec![("appName".to_owned(), "from the URL".to_owned())],
            ..target(vec![server.address.clone()])
        })
    };
    let request = ConnectRequest {
        credentials,
        ..request(connection)
    };
    MongoEngine::default().connect(request).await
}

#[tokio::test]
async fn every_sign_in_uses_keys_asked_for_just_then() {
    let server = AwsServer::start().await;
    let keys = Arc::new(NewKeys::default());
    let session = connect(&server, keys.clone()).await.unwrap();
    // Asking twice at once takes a second socket, which signs in on its own
    let (first, second) = tokio::join!(session.server(), session.server());
    for info in [first.unwrap(), second.unwrap()] {
        assert_eq!(info.signed_in_as.as_deref(), Some(SIGNED_IN_AS));
    }

    let sign_ins = server.sign_ins();
    assert!(sign_ins.len() > 1);
    assert_eq!(sign_ins.len(), keys.0.load(Ordering::SeqCst));
    let ids: HashSet<_> = sign_ins
        .iter()
        .map(|request| {
            assert_eq!(request.get_str("t").unwrap(), "test-token");
            let signature = request.get_str("a").unwrap();
            let (_, credential) = signature.split_once("Credential=").unwrap();
            credential.split('/').next().unwrap()
        })
        .collect();
    assert_eq!(ids.len(), sign_ins.len());
}

#[tokio::test]
async fn an_application_name_in_the_url_loses() {
    let server = AwsServer::start().await;
    connect(&server, Arc::new(NewKeys::default()))
        .await
        .unwrap();
    let names = server.applications();
    assert!(!names.is_empty());
    assert!(names.iter().all(|name| name == APPLICATION), "{names:?}");
}

#[tokio::test]
async fn an_expired_aws_session_is_not_mistaken_for_a_refused_sign_in() {
    let server = AwsServer::start().await;
    let error = connect(&server, Arc::new(NoSession)).await.err();
    assert_eq!(error, Some(expired()));
    assert_eq!(server.sign_ins(), []);
}
