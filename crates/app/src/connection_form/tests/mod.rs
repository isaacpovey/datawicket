mod form;
mod new_ssh_host;
mod url;

use std::{path::PathBuf, sync::Arc};

use datawicket_core::{
    connection::{Connection, ConnectionId, Environment, Route, RouteKind, SignInKind},
    engine::Engine,
};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::EngineRegistry;
use datawicket_sqlserver::SqlServerEngine;

use super::{
    address::{self, Spec},
    choices::{Choice, Clash, Field, PasswordBox},
    draft::{Draft, Origin, TlsKind, followed_region},
};

const RDS: &str = "postgres://app@shop.abc123.eu-west-1.rds.amazonaws.com/shop";
const ATLAS: &str = "mongodb+srv://activity.abc12.mongodb.net/activity?authMechanism=MONGODB-AWS&authSource=$external";
const LOCAL: &str = "postgres://localhost/shop";

fn engines() -> EngineRegistry {
    let engines: Vec<Arc<dyn Engine>> = vec![
        Arc::new(PostgresEngine::default()),
        Arc::new(MongoEngine::default()),
        Arc::new(SqlServerEngine::default()),
    ];
    EngineRegistry::new(engines)
}

fn empty(engine: usize) -> Draft {
    let origin = Origin {
        id: ConnectionId::generate(),
        position: 0,
        saved: None,
        home: PathBuf::from("/Users/me"),
    };
    Draft::new((origin, None), Arc::clone(&engines().engines()[engine]))
}

fn spec(url: &str) -> Spec {
    let address = address::read(url, &engines()).unwrap();
    address
        .spec
        .unwrap_or_else(|error| panic!("{url}: {error:?}"))
}

fn pasted(url: &str) -> Draft {
    empty(0).import(&spec(url))
}

#[track_caller]
fn assert_reasons<const N: usize>(cases: [(&str, Draft, Choice, Option<Clash>); N]) {
    for (name, draft, choice, reason) in cases {
        assert_eq!(draft.why_not(choice), reason, "{name}: {choice:?}");
    }
}

#[test]
fn postgres_choices_that_do_not_work_together_say_why() {
    use Choice::{Route, SignIn, Tls};
    let iam = |draft: &Draft| draft.with(SignIn(SignInKind::AwsIam));
    let off = Tls(TlsKind::Off);
    let ssh = Route(RouteKind::Ssh);
    let ssm = Route(RouteKind::AwsSsm);
    let with_iam = SignIn(SignInKind::AwsIam);
    let by_iam = || Some(Clash::SignIn(SignInKind::AwsIam));
    assert_reasons([
        ("postgres without a host", empty(0), ssh, None),
        ("postgres", pasted(RDS), ssh, None),
        ("postgres", pasted(RDS), ssm, None),
        ("postgres", pasted(RDS), off, None),
        ("postgres with iam", iam(&pasted(RDS)), ssh, by_iam()),
        ("postgres with iam", iam(&pasted(RDS)), ssm, None),
        ("postgres with iam", iam(&pasted(RDS)), off, by_iam()),
        (
            "postgres through ssh",
            pasted(RDS).with(ssh),
            with_iam,
            Some(Clash::Route(RouteKind::Ssh)),
        ),
        (
            "postgres through ssm",
            pasted(RDS).with(ssm),
            with_iam,
            None,
        ),
        (
            "postgres without tls",
            pasted(LOCAL),
            with_iam,
            Some(Clash::NeedsCheckedCertificate),
        ),
    ]);
}

#[test]
fn mongodb_choices_that_do_not_work_together_say_why() {
    let ssh = Choice::Route(RouteKind::Ssh);
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    assert_reasons([
        (
            "mongo with a user",
            pasted("mongodb://app@db.example.com/activity?tls=true"),
            with_iam,
            Some(Clash::NeedsNoUser),
        ),
        (
            "mongo with an option",
            pasted("mongodb://db.example.com/activity?tls=true&authSource=admin"),
            with_iam,
            Some(Clash::Option("authSource".to_owned())),
        ),
        (
            "mongo with two hosts",
            pasted("mongodb://one.example.com,two.example.com/activity"),
            ssh,
            Some(Clash::NeedsSingleHost),
        ),
        (
            "mongo with tls",
            pasted("mongodb://db.example.com/activity?tls=true"),
            ssh,
            Some(Clash::NeedsTlsOff),
        ),
        (
            "atlas",
            pasted(ATLAS),
            Choice::SignIn(SignInKind::None),
            None,
        ),
    ]);
}

/// Its only way to sign in is picked from the start, so nothing else is ruled out by "None".
#[test]
fn an_engine_that_needs_a_password_asks_for_one_from_the_start() {
    let sql_server = Arc::clone(&engines().engines()[2]);
    let drafts = [
        ("new", empty(2)),
        (
            "after Postgres",
            empty(0).with_engine(Arc::clone(&sql_server)),
        ),
        (
            "after None in Postgres",
            empty(0)
                .with(Choice::SignIn(SignInKind::None))
                .with_engine(sql_server),
        ),
    ];
    for (name, draft) in drafts {
        assert_eq!(draft.sign_in(), SignInKind::Password, "{name}");
        assert!(draft.fields(None).contains(&Field::Password), "{name}");
        for tls in [TlsKind::Verified, TlsKind::Unverified, TlsKind::Off] {
            assert_eq!(draft.why_not(Choice::Tls(tls)), None, "{name}: {tls:?}");
        }
        assert_eq!(
            draft.routes(),
            [RouteKind::Direct, RouteKind::Ssh, RouteKind::AwsSsm],
            "{name}"
        );
    }
}

#[test]
fn only_routes_the_address_allows_are_offered() {
    use RouteKind::{AwsSsm, Direct, Ssh};
    let cases = [
        (empty(0), vec![Direct, Ssh, AwsSsm]),
        (empty(1), vec![Direct, Ssh]),
        (pasted("mongodb://db.example.com"), vec![Direct, Ssh]),
        (
            pasted("mongodb://one.example.com,two.example.com"),
            vec![Direct],
        ),
        (pasted(ATLAS), vec![Direct]),
    ];
    for (draft, routes) in cases {
        assert_eq!(draft.routes(), routes, "{}", draft.texts.hosts);
    }
}

#[test]
fn the_fields_are_the_ones_that_matter() {
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let ssm = Choice::Route(RouteKind::AwsSsm);
    let ssh = Choice::Route(RouteKind::Ssh);
    for (draft, url, expected) in [
        (
            pasted(RDS).with(with_iam).with(ssm),
            Some(RDS),
            "SignIn Route Profile Region Instance Database",
        ),
        (pasted(ATLAS), Some(ATLAS), "SignIn Profile"),
        (pasted(RDS), Some(RDS), "SignIn Route Password Database"),
        (
            pasted(RDS).with(ssh),
            Some(RDS),
            "SignIn Route Password SshHost SshUser SshKey",
        ),
        (
            pasted(RDS).with(ssm),
            Some(RDS),
            "SignIn Route Password Profile Region Instance",
        ),
        (pasted(LOCAL), Some(LOCAL), "Tls SignIn Route Database"),
        (
            empty(0),
            None,
            "Engine Tls Hosts RootCertificate SignIn Route User Database",
        ),
        (
            empty(1).with(with_iam),
            None,
            "Engine Tls Hosts RootCertificate SignIn Route Profile Database",
        ),
    ] {
        let fields = draft.fields(url.map(spec).as_ref());
        let fields: Vec<_> = fields.iter().map(|field| format!("{field:?}")).collect();
        assert_eq!(fields.join(" "), expected, "{url:?}");
    }
}

#[test]
fn production_is_picked_beforehand_when_the_host_or_name_says_so() {
    use Environment::{Development, Production, Staging};
    let cases = [
        ("", "db.example.com", Development),
        ("", "shop-prod.example.com", Production),
        ("Shop PROD", "db.example.com", Production),
        ("shop staging", "db.example.com", Development),
    ];
    for (name, host, environment) in cases {
        let mut draft = empty(0);
        name.clone_into(&mut draft.texts.name);
        host.clone_into(&mut draft.texts.hosts);
        assert_eq!(draft.environment(), environment, "{name} {host}");
        draft.picked.environment = Some(Staging);
        assert_eq!(draft.environment(), Staging, "{name} {host}");
    }
}

#[test]
fn the_region_follows_the_host_until_somebody_types_one() {
    let with = |region: &str, host: &str| {
        let mut draft = empty(0);
        region.clone_into(&mut draft.texts.region);
        host.clone_into(&mut draft.texts.hosts);
        draft
    };
    let ireland = "shop.abc123.eu-west-1.rds.amazonaws.com";
    let sydney = "shop.abc123.ap-southeast-2.rds.amazonaws.com";
    let cases = [
        (with("", ""), ireland, Some("eu-west-1")),
        (with("eu-west-1", ireland), sydney, Some("ap-southeast-2")),
        (with("eu-west-1", ireland), "localhost", Some("")),
        (with("us-east-1", ireland), sydney, None),
    ];
    for (before, host, region) in cases {
        let now = with(&before.texts.region, host);
        let followed = followed_region(&before, &now);
        assert_eq!(
            followed.as_deref(),
            region,
            "{} to {host}",
            before.texts.hosts
        );
    }
}

fn signed_in(mut draft: Draft) -> Draft {
    draft.picked.profile = Some("shop-staging".to_owned());
    draft
}

fn first_gap(draft: &Draft, password: PasswordBox) -> Option<Field> {
    draft.gap(password).map(|gap| gap.field)
}

#[test]
fn the_first_thing_that_is_missing_comes_first() {
    use PasswordBox::{Empty, Filled, Saved};
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let ssm = Choice::Route(RouteKind::AwsSsm);
    let ssh = Choice::Route(RouteKind::Ssh);
    let mut bad_port = empty(0);
    bad_port.texts.hosts = "localhost:99999".to_owned();
    let no_user = pasted("mongodb://db.example.com").with(Choice::SignIn(SignInKind::Password));
    let no_region = signed_in(pasted(LOCAL).with(ssm));
    let no_instance = signed_in(pasted(RDS).with(ssm));
    for (draft, password, field) in [
        (empty(0), Empty, Some(Field::Hosts)),
        (bad_port, Empty, Some(Field::Hosts)),
        (pasted(LOCAL), Empty, None),
        (pasted(RDS), Empty, Some(Field::Password)),
        (pasted(RDS), Filled, None),
        (pasted(RDS), Saved, None),
        (no_user, Filled, Some(Field::User)),
        (pasted(RDS).with(with_iam), Empty, Some(Field::Profile)),
        (signed_in(pasted(RDS).with(with_iam)), Empty, None),
        (pasted(ATLAS), Empty, None),
        (no_region, Empty, Some(Field::Region)),
        (no_instance, Filled, Some(Field::Instance)),
        (pasted(LOCAL).with(ssh), Empty, Some(Field::SshHost)),
    ] {
        let gap = first_gap(&draft, password);
        assert_eq!(gap, field, "{} {password:?}", draft.texts.hosts);
    }
}

#[test]
fn the_bastion_can_be_in_another_region() {
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let ssm = Choice::Route(RouteKind::AwsSsm);
    let mut one_region = signed_in(pasted(RDS).with(with_iam).with(ssm));
    one_region.texts.instance = "i-0a12bc34de56f7890".to_owned();
    let mut saved = one_region.connection();
    if let Route::AwsSsm { region, .. } = &mut saved.route {
        "us-east-1".clone_into(region);
    }
    let mut again = reopened(&saved, &one_region);
    assert_eq!(again.connection(), saved);
    let has_own = |draft: &Draft| draft.fields(None).contains(&Field::TunnelRegion);
    assert!(has_own(&again) && !has_own(&one_region));
    // Emptying the field makes it the same one again.
    again.texts.tunnel_region.clear();
    assert_eq!(again.connection(), one_region.connection());
}

/// Nothing is missing, but the engine cannot do it.
#[test]
fn choices_that_clash_cannot_be_saved() {
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let two_hosts = pasted("mongodb://one.example.com,two.example.com");
    let mut through_ssh = two_hosts.with(Choice::Route(RouteKind::Ssh));
    through_ssh.texts.ssh_host = "bastion".to_owned();
    let mut without_tls = signed_in(pasted(LOCAL).with(with_iam));
    without_tls.texts.region = "eu-west-1".to_owned();
    for (draft, field) in [
        (through_ssh, Field::Route),
        (without_tls, Field::SignIn),
        (
            signed_in(pasted("mongodb://localhost").with(with_iam)),
            Field::SignIn,
        ),
    ] {
        let gap = first_gap(&draft, PasswordBox::Empty);
        assert_eq!(gap, Some(field), "{}", draft.texts.hosts);
    }
}

#[test]
fn a_saved_connection_comes_back_as_it_was() {
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let mut through_ssm = pasted(RDS).with(with_iam);
    through_ssm.picked.route = RouteKind::AwsSsm;
    through_ssm.picked.profile = Some("shop-staging".to_owned());
    through_ssm.picked.tunnel_profile = Some("shared".to_owned());
    through_ssm.texts.instance = "i-0a12bc34de56f7890".to_owned();
    let mut through_ssh = pasted(LOCAL).with(Choice::Route(RouteKind::Ssh));
    through_ssh.texts.ssh_host = "bastion.example.com:2222".to_owned();
    through_ssh.texts.ssh_user = "me".to_owned();
    through_ssh.texts.ssh_key = "~/keys/id_ed25519".to_owned();
    let mut through_config = through_ssh.clone();
    through_config.texts.ssh_host = "bastion".to_owned();
    let two_hosts = pasted("mongodb://[::1]:27018,two.example.com/activity?replicaSet=rs0");
    for draft in [
        through_ssm,
        through_ssh,
        through_config,
        two_hosts,
        pasted(ATLAS),
    ] {
        let saved = draft.connection();
        assert_eq!(reopened(&saved, &draft).connection(), saved);
    }
}

fn reopened(saved: &Connection, draft: &Draft) -> Draft {
    let (engine, home) = (Arc::clone(&draft.picked.engine), draft.origin.home.clone());
    Draft::of((saved, engine), home)
}

#[test]
fn a_new_url_keeps_choices_that_still_work() {
    let with_iam = Choice::SignIn(SignInKind::AwsIam);
    let ssm = Choice::Route(RouteKind::AwsSsm);
    let chosen = pasted(RDS).with(with_iam).with(ssm);
    let cases = [
        (RDS, SignInKind::AwsIam, RouteKind::AwsSsm),
        // Without TLS there is no signing in with IAM.
        (LOCAL, SignInKind::None, RouteKind::Direct),
        (ATLAS, SignInKind::AwsIam, RouteKind::Direct),
    ];
    for (url, sign_in, route) in cases {
        let draft = chosen.import(&spec(url));
        assert_eq!(draft.sign_in(), sign_in, "{url}");
        assert_eq!(draft.picked.route, route, "{url}");
        assert_eq!(draft.refusal(), None, "{url}");
    }
}
