// Adapted from dbflux crates/dbflux_driver_mongodb/src/aws_iam/tests.rs at
// 9494af22a552e5fe50c557373bb8c3f9d223b652.

use datawicket_core::{
    connection::{Connection, RouteKind, SignIn},
    engine::{Engine, SpecError},
};
use datawicket_mongo::MongoEngine;

use crate::support::{host, saved, ssh, ssm};

const SRV: &str = "mongodb+srv://cluster.example.test/app?authMechanism=MONGODB-AWS&readPreference=secondaryPreferred";
const HOSTS: &str = "mongodb://seed:27018,peer:27019/app?authMechanism=MONGODB-AWS&tls=true";

/// The checks a pasted URL goes through on its way to being saved.
fn check(url: &str) -> Result<Connection, SpecError> {
    let engine = MongoEngine::default();
    let connection = saved(engine.parse_url(url)?);
    engine.validate(&connection)?;
    Ok(connection)
}

#[test]
fn the_mechanism_becomes_the_sign_in() {
    let sign_in = SignIn::AwsIam {
        profile: "default".to_owned(),
        region: None,
    };
    for url in [
        SRV,
        HOSTS,
        "mongodb://a,b/?AUTHMECHANISM=MONGODB%2DAWS&tls=true",
    ] {
        let connection = check(url).unwrap();
        assert_eq!(connection.sign_in, sign_in, "{url}");
    }
    let named_like_it = check("mongodb://a/?appName=MONGODB-AWS").unwrap();
    assert_eq!(named_like_it.sign_in, SignIn::None);
}

#[test]
fn hosts_and_other_options_are_kept() {
    let connection = check(SRV).unwrap();
    assert!(connection.target.discover_hosts);
    assert_eq!(
        connection.target.options,
        [("readPreference".to_owned(), "secondaryPreferred".to_owned())]
    );
    assert_eq!(
        check(HOSTS).unwrap().target.hosts,
        [host("seed", 27018), host("peer", 27019)]
    );
}

#[test]
fn unverified_tls_and_secrets_in_the_url_are_refused() {
    use SpecError::{ConflictingOption, EmbeddedCredentials, NeedsVerifiedTls, UnknownUrl};

    let secret = "AWS_SESSION_TOKEN:test-secret";
    for (hosts, options, expected) in [
        ("mongodb://a", "", NeedsVerifiedTls),
        ("mongodb://a,%2Ftmp%2Fmongo.sock", "&tls=true", UnknownUrl),
        (
            "mongodb+srv://a.example.test",
            "&tls=false",
            NeedsVerifiedTls,
        ),
        ("mongodb://a", "&tlsInsecure=true", NeedsVerifiedTls),
        (
            "mongodb://a",
            "&tlsAllowInvalidCertificates=true",
            NeedsVerifiedTls,
        ),
        (
            "mongodb://a",
            "&tls=true&tlsAllowInvalidHostnames=true",
            UnknownUrl,
        ),
        (
            "mongodb://a",
            "&tls=true&authSource=admin",
            ConflictingOption("authSource".to_owned()),
        ),
        (
            "mongodb://a",
            &format!("&tls=true&authMechanismProperties={secret}"),
            EmbeddedCredentials,
        ),
        ("mongodb://:test-secret@a", "&tls=true", EmbeddedCredentials),
        (
            "mongodb://key:test-secret@a",
            "&tls=true",
            EmbeddedCredentials,
        ),
    ] {
        let url = format!("{hosts}/?authMechanism=MONGODB-AWS{options}");
        assert_eq!(check(&url).unwrap_err(), expected, "{url}");
    }
}

#[test]
fn tunnels_are_refused() {
    let engine = MongoEngine::default();
    let connection = check(HOSTS).unwrap();
    for (route, kind) in [(ssm(), RouteKind::AwsSsm), (ssh(), RouteKind::Ssh)] {
        let tunnelled = Connection {
            route,
            ..connection.clone()
        };
        assert_eq!(engine.validate(&tunnelled), Err(SpecError::Route(kind)));
    }
}
