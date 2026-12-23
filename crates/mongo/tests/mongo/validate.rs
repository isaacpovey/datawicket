use datawicket_core::{
    connection::{Connection, RouteKind, SignIn, SignInKind, Target, Tls},
    engine::{Engine, SpecError},
};
use datawicket_mongo::MongoEngine;

use crate::support::{direct, host, iam, ssh, ssm, target, verified};

fn validate(connection: &Connection) -> Result<(), SpecError> {
    MongoEngine::default().validate(connection)
}

fn one_host() -> Target {
    target(vec![host("db.activity.example", 27017)])
}

fn with_options(options: &[(&str, &str)]) -> Target {
    Target {
        options: options
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..one_host()
    }
}

fn with_user(name: &str) -> Target {
    Target {
        user: Some(name.to_owned()),
        ..one_host()
    }
}

#[test]
fn iam_goes_direct_over_verified_tls_with_nothing_else_to_sign_in_with() {
    let check = |target, tls| {
        validate(&Connection {
            sign_in: iam(),
            tls,
            ..direct(target)
        })
    };
    let options = |name, value| with_options(&[(name, value)]);
    let conflict = |name: &str| Err(SpecError::ConflictingOption(name.to_owned()));
    for (target, tls, expected) in [
        (one_host(), verified(), Ok(())),
        (options("authSource", "$external"), verified(), Ok(())),
        (one_host(), Tls::Off, Err(SpecError::NeedsVerifiedTls)),
        (
            one_host(),
            Tls::Unverified,
            Err(SpecError::NeedsVerifiedTls),
        ),
        (
            with_user("reader"),
            verified(),
            Err(SpecError::EmbeddedCredentials),
        ),
        (
            options("authmechanismproperties", "AWS_SESSION_TOKEN:secret"),
            verified(),
            Err(SpecError::EmbeddedCredentials),
        ),
        (
            options("authSource", "admin"),
            verified(),
            conflict("authSource"),
        ),
        (
            options("authMechanism", "PLAIN"),
            verified(),
            conflict("authMechanism"),
        ),
        (
            options("tlsInsecure", "true"),
            verified(),
            conflict("tlsInsecure"),
        ),
    ] {
        assert_eq!(check(target.clone(), tls), expected, "{target:?}");
    }
}

#[test]
fn ssh_leads_to_one_host_without_tls() {
    let check = |target, tls| {
        validate(&Connection {
            route: ssh(),
            tls,
            ..direct(target)
        })
    };
    let refused = Err(SpecError::Route(RouteKind::Ssh));
    let two_hosts = target(vec![host("one.example", 27017), host("two.example", 27017)]);
    let looked_up = Target {
        discover_hosts: true,
        ..one_host()
    };
    assert_eq!(check(one_host(), Tls::Off), Ok(()));
    assert_eq!(check(one_host(), Tls::Unverified), refused);
    assert_eq!(check(one_host(), verified()), refused);
    assert_eq!(check(two_hosts, Tls::Off), refused);
    assert_eq!(check(looked_up, Tls::Off), refused);
}

#[test]
fn session_manager_is_not_supported() {
    let connection = Connection {
        route: ssm(),
        ..direct(one_host())
    };
    assert_eq!(
        validate(&connection),
        Err(SpecError::Route(RouteKind::AwsSsm))
    );
}

/// Without this the driver would use whatever AWS keys it finds on the machine.
#[test]
fn the_aws_mechanism_needs_the_aws_sign_in() {
    let options = [("authMechanism", "MONGODB-AWS")];
    let anonymous = Connection {
        tls: verified(),
        ..direct(with_options(&options))
    };
    let with_password = Connection {
        sign_in: SignIn::Password,
        target: Target {
            user: Some("reader".to_owned()),
            ..with_options(&options)
        },
        ..anonymous.clone()
    };
    let refused = Err(SpecError::SignIn(SignInKind::AwsIam));
    assert_eq!(validate(&anonymous), refused);
    assert_eq!(validate(&with_password), refused);
}

#[test]
fn a_password_belongs_to_a_user() {
    let check = |target| {
        validate(&Connection {
            sign_in: SignIn::Password,
            ..direct(target)
        })
    };
    let refused = Err(SpecError::MissingUser);
    assert_eq!(check(with_user("reader")), Ok(()));
    assert_eq!(check(with_user("")), refused);
    assert_eq!(check(one_host()), refused);
}

#[test]
fn a_target_has_hosts_with_ports() {
    let looked_up = |hosts| Target {
        discover_hosts: true,
        ..target(hosts)
    };
    let (one, two) = (host("one.example", 27017), host("two.example", 27018));
    for (target, expected) in [
        (target(vec![one.clone(), two.clone()]), Ok(())),
        (looked_up(vec![one.clone()]), Ok(())),
        (looked_up(vec![one, two]), Err(SpecError::UnknownUrl)),
        (target(vec![]), Err(SpecError::UnknownUrl)),
        (target(vec![host("", 27017)]), Err(SpecError::UnknownUrl)),
        (target(vec![host("a", 0)]), Err(SpecError::UnknownUrl)),
    ] {
        assert_eq!(validate(&direct(target.clone())), expected, "{target:?}");
    }
}

#[test]
fn saved_options_cannot_smuggle_in_more_options() {
    for (name, value) in [("appName=a&tls", "true"), ("nonsense", "1")] {
        let connection = direct(with_options(&[(name, value)]));
        assert_eq!(validate(&connection), Err(SpecError::UnknownUrl), "{name}");
    }
    let connection = direct(with_options(&[("appName", "a&tlsInsecure=true")]));
    assert_eq!(validate(&connection), Ok(()));
}
