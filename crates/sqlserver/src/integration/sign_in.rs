use std::{net::Ipv4Addr, sync::Arc};

use datawicket_core::{
    connection::Tls,
    engine::{Engine, EngineError},
    value::Value,
};

use super::{
    console::{Console, FixedPassword, plain},
    on_each_version,
    server::{LOCAL_NAME, Server, USER},
};
use crate::SqlServerEngine;

on_each_version!(who_and_where, refused, certificates, from_a_url);

const ENCRYPTED: &str = "select cast(connectionproperty('protocol_type') as varchar(10)), encrypt_option \
     from sys.dm_exec_connections where session_id = @@spid";

async fn who_and_where(server: Server) {
    let console = Console::open(&server).await;
    let about = console.session.server().await.unwrap();
    assert_eq!(about.signed_in_as.as_deref(), Some(USER));
    assert!(about.version.starts_with("14.") || about.version.starts_with("17."));
    let place = "select db_name(), app_name()";
    let expected = [server.database.clone(), "DataWicket tests".to_owned()];
    assert_eq!(console.rows(place).await, [expected.map(Value::Text)]);
}

async fn refused(server: Server) {
    let mut request = plain(&server);
    request.credentials = Arc::new(FixedPassword("wrong"));
    let refused = Console::connect(request).await.err();
    assert_eq!(refused, Some(EngineError::SignInRefused));

    let mut request = plain(&server);
    request.connection.target.hosts[0].port = 1;
    let unreachable = Console::connect(request).await.err();
    let host = Ipv4Addr::LOCALHOST.to_string();
    assert_eq!(unreachable, Some(EngineError::Unreachable { host }));
}

async fn certificates(server: Server) {
    let connect = |(host, tls): (&str, Tls)| {
        let mut request = plain(&server);
        host.clone_into(&mut request.connection.target.hosts[0].host);
        request.dial = Some((Ipv4Addr::LOCALHOST, server.port()).into());
        request.connection.tls = tls;
        Console::connect(request)
    };
    let unknown_authority = Tls::Verified {
        root_certificate: None,
    };
    for tls in [server.trusted(), Tls::Unverified] {
        let console = connect((LOCAL_NAME, tls)).await.unwrap();
        let admin = Console::admin(&server).await;
        drop(admin);
        assert_eq!(console.value("select 1").await, Value::Int32(1));
    }
    let refused = connect((LOCAL_NAME, unknown_authority)).await.err();
    let host = LOCAL_NAME.to_owned();
    assert_eq!(refused, Some(EngineError::Certificate { host }));

    let mut request = super::console::as_admin(&server, "master");
    request.connection.tls = Tls::Unverified;
    let console = Console::connect(request).await.unwrap();
    assert_eq!(
        console.rows(ENCRYPTED).await[0][1],
        Value::Text("TRUE".to_owned())
    );
}

async fn from_a_url(server: Server) {
    let engine = SqlServerEngine::default();
    let url = format!(
        "sqlserver://{USER}@127.0.0.1:{}/{}?encrypt=false",
        server.port(),
        server.database
    );
    let parsed = engine.parse_url(&url).unwrap();
    let mut request = plain(&server);
    request.connection.target = parsed.target;
    request.connection.tls = parsed.tls;
    let console = Console::connect(request).await.unwrap();
    let expected = Value::Text(server.database.clone());
    assert_eq!(console.value("select db_name()").await, expected);
}
