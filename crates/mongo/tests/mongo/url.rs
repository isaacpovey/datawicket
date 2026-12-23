use datawicket_core::{
    connection::{SignIn, Target, Tls},
    engine::{Engine, ParsedUrl, SpecError},
};
use datawicket_mongo::MongoEngine;
use secrecy::ExposeSecret;

use crate::support::{host, target, verified};

fn parse(url: &str) -> Result<ParsedUrl, SpecError> {
    MongoEngine::default().parse_url(url)
}

#[test]
fn every_part_is_decoded() {
    let parsed = parse(
        "mongodb://activity%40reader:p%40ss%2Fword%3F@one.example:27018,two.example/activity\
         ?tls=true&tlsCAFile=%2Fcerts%2Factivity%20ca.pem&replicaSet=rs%200&authSource=admin",
    )
    .unwrap();
    assert_eq!(
        parsed.target,
        Target {
            user: Some("activity@reader".to_owned()),
            database: Some("activity".to_owned()),
            options: vec![
                ("replicaSet".to_owned(), "rs 0".to_owned()),
                ("authSource".to_owned(), "admin".to_owned()),
            ],
            ..target(vec![host("one.example", 27018), host("two.example", 27017)])
        }
    );
    assert_eq!(
        parsed.tls,
        Tls::Verified {
            root_certificate: Some("/certs/activity ca.pem".into())
        }
    );
    assert_eq!(parsed.sign_in, SignIn::Password);
    assert_eq!(parsed.password.unwrap().expose_secret(), "p@ss/word?");
}

#[test]
fn a_name_for_a_lookup_is_kept_and_uses_tls() {
    let parsed = parse("mongodb+srv://cluster.example.test").unwrap();
    assert_eq!(
        parsed.target,
        Target {
            discover_hosts: true,
            ..target(vec![host("cluster.example.test", 27017)])
        }
    );
    assert_eq!(parsed.tls, verified());
    assert_eq!(parsed.sign_in, SignIn::None);
    assert!(parsed.password.is_none());
}

#[test]
fn a_user_without_a_password_still_signs_in() {
    let parsed = parse("mongodb://reader@localhost").unwrap();
    assert_eq!(parsed.target.user.as_deref(), Some("reader"));
    assert_eq!(parsed.sign_in, SignIn::Password);
    assert!(parsed.password.is_none());
}

#[test]
fn a_certificate_signs_in_by_itself() {
    let parsed = parse(
        "mongodb://db.example/?authMechanism=MONGODB-X509&tlsCertificateKeyFile=%2Fcerts%2Fme.pem",
    )
    .unwrap();
    assert_eq!(parsed.sign_in, SignIn::None);
    assert_eq!(parsed.tls, verified());
    assert_eq!(
        parsed.target.options,
        [
            ("authMechanism".to_owned(), "MONGODB-X509".to_owned()),
            (
                "tlsCertificateKeyFile".to_owned(),
                "/certs/me.pem".to_owned()
            ),
        ]
    );
}

#[test]
fn tls_options_move_out_of_the_options() {
    for (url, expected) in [
        ("mongodb://a", Tls::Off),
        ("mongodb://a/?tls=false", Tls::Off),
        ("mongodb+srv://a.example.test/?ssl=false", Tls::Off),
        ("mongodb://a/?ssl=true", verified()),
        ("mongodb://a/?TLS=true", verified()),
        ("mongodb://a/?tlsInsecure=false&tls=true", verified()),
        ("mongodb://a/?tlsInsecure=true", Tls::Unverified),
        (
            "mongodb+srv://a.example.test/?tlsAllowInvalidCertificates=true",
            Tls::Unverified,
        ),
    ] {
        let parsed = parse(url).unwrap();
        assert_eq!(parsed.tls, expected, "{url}");
        assert_eq!(parsed.target.options, [], "{url}");
    }
}

#[test]
fn refused_urls() {
    for (url, expected) in [
        ("postgres://localhost", SpecError::UnknownUrl),
        ("mongodb://", SpecError::UnknownUrl),
        ("mongodb://a:0", SpecError::UnknownUrl),
        ("mongodb://%2Ftmp%2Fmongo.sock", SpecError::UnknownUrl),
        ("mongodb+srv://a.example.test:27017", SpecError::UnknownUrl),
        (
            "mongodb+srv://a.example.test,b.example.test",
            SpecError::UnknownUrl,
        ),
        ("mongodb://a/?tls", SpecError::UnknownUrl),
        ("mongodb://a/?w=1&w=2", SpecError::UnknownUrl),
        ("mongodb://a/?appName=%FF", SpecError::UnknownUrl),
        (
            "mongodb://a/?tls=true&tlsAllowInvalidHostnames=true",
            SpecError::UnknownUrl,
        ),
        (
            "mongodb://a/?tlsCertificateKeyFilePassword=secret",
            SpecError::UnknownUrl,
        ),
        (
            "mongodb://a/?proxyHost=b&proxyPassword=secret",
            SpecError::UnknownUrl,
        ),
        (
            "mongodb://a/?authMechanismProperties=AWS_SESSION_TOKEN:secret",
            SpecError::EmbeddedCredentials,
        ),
    ] {
        assert_eq!(parse(url).unwrap_err(), expected, "{url}");
    }
}
