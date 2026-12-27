use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{
    connection::{
        Connection, ConnectionId, EngineId, Environment, HostPort, Route, SignIn, Target, Tls,
    },
    engine::{AwsKeys, ConnectRequest, Credentials, EngineError, ParsedUrl},
};
use secrecy::SecretString;

pub const APPLICATION: &str = "DataWicket tests";

pub fn host(name: &str, port: u16) -> HostPort {
    HostPort {
        host: name.to_owned(),
        port,
    }
}

pub fn target(hosts: Vec<HostPort>) -> Target {
    Target {
        hosts,
        reader: None,
        discover_hosts: false,
        user: None,
        database: None,
        options: vec![],
    }
}

pub fn direct(target: Target) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "activity".to_owned(),
        engine: EngineId("mongo".to_owned()),
        environment: Environment::Development,
        read_only: false,
        target,
        sign_in: SignIn::None,
        route: Route::Direct,
        tls: Tls::Off,
    }
}

/// What the app saves after somebody pastes a URL.
pub fn saved(url: ParsedUrl) -> Connection {
    Connection {
        sign_in: url.sign_in,
        tls: url.tls,
        ..direct(url.target)
    }
}

pub fn ssh() -> Route {
    Route::Ssh {
        host: "bastion.activity.example".to_owned(),
        port: 22,
        user: "activity".to_owned(),
        key: None,
    }
}

pub fn ssm() -> Route {
    Route::AwsSsm {
        instance: "i-0123456789abcdef0".to_owned(),
        profile: "activity".to_owned(),
        region: "eu-west-1".to_owned(),
    }
}

pub fn iam() -> SignIn {
    SignIn::AwsIam {
        profile: "activity".to_owned(),
        region: None,
    }
}

pub fn verified() -> Tls {
    Tls::Verified {
        root_certificate: None,
    }
}

/// Answers with one password, or refuses when there is none.
pub struct Password(pub Option<&'static str>);

#[async_trait]
impl Credentials for Password {
    async fn password(&self) -> Result<SecretString, EngineError> {
        self.0
            .map(SecretString::from)
            .ok_or(EngineError::SignInRefused)
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(EngineError::SignInRefused)
    }
}

pub fn request(connection: Connection) -> ConnectRequest {
    ConnectRequest {
        connection,
        dial: None,
        credentials: Arc::new(Password(None)),
        application_name: APPLICATION.to_owned(),
    }
}
