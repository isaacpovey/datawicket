use std::fs;

use datawicket_aws::{AwsProfiles, ProfileFault, SessionState};
use secrecy::ExposeSecret;

use crate::{
    own_process::in_own_process,
    server::{Answers, FakeAws, SSO_KEYS, STS_KEYS},
    support::{FUTURE, SHOP_SESSION_TOKEN, TestFiles, write_config, write_sso_token},
};

const ANSWERS: Answers = Answers {
    sso: SSO_KEYS,
    sts: STS_KEYS,
};

/// Keys and settings for another account, as a shell might export them.
const OTHER_ACCOUNT: &[(&str, &str)] = &[
    ("AWS_ACCESS_KEY_ID", "ENVIRONMENT"),
    ("AWS_SECRET_ACCESS_KEY", "environment-secret"),
    ("AWS_SESSION_TOKEN", "environment-session"),
    ("AWS_PROFILE", "other"),
];

fn config(endpoint: &str) -> String {
    format!(
        "
[profile keys]
aws_access_key_id = FILEKEY
aws_secret_access_key = file-secret

[profile other]
aws_access_key_id = OTHER
aws_secret_access_key = other-secret

[profile sso]
sso_session = shop
sso_account_id = 111122223333
sso_role_name = Reader
endpoint_url = {endpoint}

[sso-session shop]
sso_region = us-east-1
sso_start_url = https://shop.example.com/start

[profile role]
role_arn = arn:aws:iam::111122223333:role/Second
role_session_name = datawicket
external_id = shop-id
source_profile = middle
endpoint_url = {endpoint}

[profile middle]
role_arn = arn:aws:iam::111122223333:role/First
source_profile = sso

[profile role-from-keys]
role_arn = arn:aws:iam::111122223333:role/Reader
source_profile = keys-and-role
endpoint_url = {endpoint}

[profile keys-and-role]
role_arn = arn:aws:iam::111122223333:role/NotThisOne
source_profile = sso
aws_access_key_id = MIDDLEKEY
aws_secret_access_key = middle-secret
"
    )
}

#[test]
fn a_named_profile_wins_over_exported_keys() {
    in_own_process(
        "keys::a_named_profile_wins_over_exported_keys",
        OTHER_ACCOUNT,
        async |home| {
            let aws = FakeAws::start(ANSWERS).await;
            write_config(home, &config(&aws.url));
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);
            for (profile, access_key_id) in [("keys", "FILEKEY"), ("sso", "SSOKEY")] {
                let keys = AwsProfiles::default().profile_keys(profile).await.unwrap();
                assert_eq!(keys.access_key_id, access_key_id);
            }
        },
    );
}

#[test]
fn roles_are_assumed_in_order_from_the_source_profile() {
    in_own_process(
        "keys::roles_are_assumed_in_order_from_the_source_profile",
        OTHER_ACCOUNT,
        async |home| {
            let aws = FakeAws::start(ANSWERS).await;
            write_config(home, &config(&aws.url));
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);

            let keys = AwsProfiles::default().profile_keys("role").await.unwrap();
            assert_eq!(keys.access_key_id, "ROLEKEY");
            assert_eq!(keys.secret_access_key.expose_secret(), "role-secret");
            assert_eq!(keys.session_token.unwrap().expose_secret(), "role-session");

            let requests = aws.requests();
            let [sso, first, second] = &requests[..] else {
                panic!("expected three requests, got {}", requests.len());
            };
            assert!(sso.contains("x-amz-sso_bearer_token: sso-token"));
            assert!(first.contains("Credential=SSOKEY/") && first.contains("role%2FFirst"));
            assert!(second.contains("Credential=ROLEKEY/") && second.contains("role%2FSecond"));
            assert!(second.contains("RoleSessionName=datawicket"));
            assert!(second.contains("ExternalId=shop-id"));
        },
    );
}

#[test]
fn keys_in_a_source_profile_win_over_its_role() {
    in_own_process(
        "keys::keys_in_a_source_profile_win_over_its_role",
        &[],
        async |home| {
            let aws = FakeAws::start(ANSWERS).await;
            write_config(home, &config(&aws.url));
            let profiles = AwsProfiles::default();
            profiles.profile_keys("role-from-keys").await.unwrap();

            let requests = aws.requests();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].contains("Credential=MIDDLEKEY/"));
            assert!(requests[0].contains("role%2FReader"));
        },
    );
}

#[tokio::test]
async fn keys_are_read_again_on_every_call() {
    let config =
        |id| format!("[profile shop]\naws_access_key_id = {id}\naws_secret_access_key = x");
    let files = TestFiles::new(&config("FIRST"), "");
    let before = files.profiles.profile_keys("shop").await.unwrap();
    fs::write(&files.config, config("SECOND")).unwrap();
    let after = files.profiles.profile_keys("shop").await.unwrap();
    assert_eq!(before.access_key_id, "FIRST");
    assert_eq!(after.access_key_id, "SECOND");
}

#[tokio::test]
async fn settings_that_cannot_work_say_so() {
    let files = TestFiles::new(
        "
[profile first]
role_arn = arn:aws:iam::111122223333:role/First
source_profile = second

[profile second]
role_arn = arn:aws:iam::111122223333:role/Second
source_profile = first

[profile lost]
role_arn = arn:aws:iam::111122223333:role/Lost
source_profile = nowhere

[profile half]
aws_access_key_id = EXAMPLE

[profile empty]
region = us-east-1

[profile no-session]
sso_session = nowhere
sso_account_id = 111122223333
sso_role_name = Reader

[profile role-with-process]
role_arn = arn:aws:iam::111122223333:role/Reader
source_profile = role-with-process
credential_process = /usr/bin/true
",
        "",
    );
    for (profile, fault) in [
        ("first", ProfileFault::Settings),
        ("lost", ProfileFault::Settings),
        ("half", ProfileFault::Settings),
        ("empty", ProfileFault::Settings),
        ("no-session", ProfileFault::Settings),
        ("role-with-process", ProfileFault::Settings),
        ("not-there", ProfileFault::Missing),
    ] {
        assert_eq!(
            files.session().check(profile).await,
            SessionState::Broken(fault),
            "{profile}"
        );
    }
}
