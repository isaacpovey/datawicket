use datawicket_core::engine::SpecError;
use secrecy::ExposeSecret;

use super::{
    super::address::{self, Unreadable},
    ATLAS, LOCAL, engines, pasted, spec,
};

/// Engine, hosts, user, database, way to sign in, TLS and password.
fn filled_in(url: &str) -> String {
    let draft = pasted(url);
    let texts = &draft.texts;
    let read = address::read(url, &engines()).unwrap();
    let password = read.password.as_ref().map(|it| it.expose_secret());
    format!(
        "{} [{}] [{}] [{}] {:?} {:?} {password:?}",
        draft.connection().engine.0,
        texts.hosts,
        texts.user,
        texts.database,
        draft.sign_in(),
        draft.picked.tls,
    )
}

#[test]
fn a_url_fills_in_the_fields() {
    for (url, fields) in [
        (
            "postgres://app:hunter2@db.example.com:5433/shop",
            r#"postgres [db.example.com:5433] [app] [shop] Password Verified Some("hunter2")"#,
        ),
        (
            "postgresql://app@db.example.com/shop?sslmode=require",
            "postgres [db.example.com:5432] [app] [shop] Password Unverified None",
        ),
        (LOCAL, "postgres [localhost:5432] [] [shop] None Off None"),
        (
            "postgres://app:hun%2Fter@[2001:db8::1]:5433/shop",
            r#"postgres [[2001:db8::1]:5433] [app] [shop] Password Verified Some("hun/ter")"#,
        ),
        (
            "postgres://app:hun/ter2@db.example.com/shop",
            r#"postgres [db.example.com:5432] [app] [shop] Password Verified Some("hun/ter2")"#,
        ),
        (
            "postgres://db.example.com/shop?user=app&password=hunter2",
            r#"postgres [db.example.com:5432] [app] [shop] Password Verified Some("hunter2")"#,
        ),
        (
            "mongodb://app:hunter2@a.example.com:27018,b.example.com/activity?tls=true",
            r#"mongo [a.example.com:27018, b.example.com:27017] [app] [activity] Password Verified Some("hunter2")"#,
        ),
        (
            ATLAS,
            "mongo [activity.abc12.mongodb.net:27017] [] [activity] AwsIam Verified None",
        ),
    ] {
        assert_eq!(filled_in(url), fields, "{url}");
        assert_eq!(pasted(url).connection().target, spec(url).target, "{url}");
    }
}

/// The URL that is left, and the password that was taken out.
#[track_caller]
fn assert_cleaned(cases: &[(&str, &str, Option<&str>)]) {
    for (url, shown, password) in cases {
        let address = address::read(url, &engines()).unwrap();
        assert_eq!(address.text, *shown, "{url}");
        let read = address.password.as_ref().map(|it| it.expose_secret());
        assert_eq!(read, *password, "{url}");
    }
}

#[test]
fn a_url_is_shown_without_its_password() {
    assert_cleaned(&[
        (
            "postgres://app:hunter2@db.example.com/shop",
            "postgres://app@db.example.com/shop",
            Some("hunter2"),
        ),
        (
            "  mongodb://app:hunter2@db.example.com/activity  ",
            "mongodb://app@db.example.com/activity",
            Some("hunter2"),
        ),
        (
            "postgres://db.example.com/shop?password=hunter2&user=app",
            "postgres://db.example.com/shop?user=app",
            Some("hunter2"),
        ),
        // The key is written another way, so nothing of the URL can be trusted to be clean.
        (
            "postgres://db.example.com/shop?p%61ssword=hunter2",
            "",
            Some("hunter2"),
        ),
        // Postgres reads it although the / should have been encoded.
        (
            "postgres://app:hun/ter2@db.example.com/shop",
            "postgres://app@db.example.com/shop",
            Some("hun/ter2"),
        ),
        (LOCAL, LOCAL, None),
    ]);
}

#[test]
fn a_broken_url_is_shown_without_its_password() {
    assert_cleaned(&[
        (
            "postgres://app:hunter2@one.example.com,two.example.com/shop",
            "postgres://app@one.example.com,two.example.com/shop",
            None,
        ),
        (
            "mysql://app:hunter2@db.example.com/shop",
            "mysql://app@db.example.com/shop",
            None,
        ),
        // The second @ should have been encoded.
        (
            "mongodb://app:hun@ter2@db.example.com/activity",
            "mongodb://app@db.example.com/activity",
            None,
        ),
        (
            "mongodb://db.example.com/?tlsCertificateKeyFilePassword=hunter2",
            "mongodb://db.example.com/",
            None,
        ),
        ("db.example.com", "db.example.com", None),
    ]);
}

#[test]
fn a_url_that_cannot_be_used_says_why() {
    let refused = |error| Some(Unreadable::Refused(error));
    let cases = [
        ("mysql://db.example.com/shop", Some(Unreadable::Scheme)),
        ("db.example.com", Some(Unreadable::Scheme)),
        ("postgres://", refused(SpecError::UnknownUrl)),
        (
            "postgres://one.example.com,two.example.com/shop",
            refused(SpecError::UnknownUrl),
        ),
        (
            "mongodb://db.example.com/?authMechanismProperties=AWS_SESSION_TOKEN:abc",
            refused(SpecError::EmbeddedCredentials),
        ),
        (LOCAL, None),
    ];
    for (url, reason) in cases {
        let address = address::read(url, &engines()).unwrap();
        assert_eq!(address.spec.err(), reason, "{url}");
    }
    assert!(address::read("  ", &engines()).is_none());
}
