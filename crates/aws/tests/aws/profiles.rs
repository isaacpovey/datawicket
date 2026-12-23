use std::fs;

use datawicket_aws::{AwsProfile, AwsProfiles, ProfileFault, ProfileKind, SessionState};
use tempfile::TempDir;

use crate::{
    own_process::in_own_process,
    support::{TestFiles, write_config},
};

const CONFIG: &str = "
[default]
region = eu-west-1

[profile session]
sso_session = shop
sso_account_id = 111122223333
sso_role_name = Reader
region = us-west-2

[sso-session shop]
sso_region = us-east-1
sso_start_url = https://shop.example.com/start

[profile start-url]
sso_start_url = https://shop.example.com/start
sso_region = us-east-1
sso_account_id = 111122223333
sso_role_name = Reader

[profile role]
role_arn = arn:aws:iam::111122223333:role/Reader
source_profile = keys

[profile process]
credential_process = /usr/local/bin/keys --for shop

[profile console]
login_session = arn:aws:iam::111122223333:user/reader
";

const CREDENTIALS: &str = "
[keys]
aws_access_key_id = EXAMPLE
aws_secret_access_key = test-only
";

fn profile(name: &str, kind: ProfileKind, region: Option<&str>) -> AwsProfile {
    AwsProfile {
        name: name.into(),
        kind,
        region: region.map(Into::into),
    }
}

#[tokio::test]
async fn lists_each_kind_of_profile_from_both_files() {
    let files = TestFiles::new(CONFIG, CREDENTIALS);
    assert_eq!(
        files.profiles.list().await.unwrap(),
        [
            profile("console", ProfileKind::Unsupported, None),
            profile("default", ProfileKind::Unsupported, Some("eu-west-1")),
            profile("keys", ProfileKind::Keys, None),
            profile("process", ProfileKind::Process, None),
            profile("role", ProfileKind::Role, None),
            profile("session", ProfileKind::Sso, Some("us-west-2")),
            profile("start-url", ProfileKind::Sso, None),
        ]
    );
}

#[tokio::test]
async fn a_file_with_a_mistake_in_it_is_refused() {
    for config in [
        "[profile shop\nregion = us-east-1",
        "[profile shop]\nregion",
    ] {
        let files = TestFiles::new(config, CREDENTIALS);
        assert_eq!(files.profiles.list().await, Err(ProfileFault::Files));
        assert_eq!(
            files.session().check("keys").await,
            SessionState::Broken(ProfileFault::Files)
        );
    }
}

#[tokio::test]
async fn an_edit_counts_on_the_next_call() {
    let files = TestFiles::new("[profile before]", "");
    assert_eq!(files.profiles.list().await.unwrap()[0].name, "before");
    fs::write(&files.config, "[profile after]").unwrap();
    assert_eq!(files.profiles.list().await.unwrap()[0].name, "after");
}

#[test]
fn reads_the_files_named_in_the_environment() {
    let directory = TempDir::new().unwrap();
    let [config, credentials] = ["config", "credentials"].map(|name| directory.path().join(name));
    fs::write(&config, "[profile from-config]").unwrap();
    fs::write(&credentials, "[from-credentials]").unwrap();
    in_own_process(
        "profiles::reads_the_files_named_in_the_environment",
        &[
            ("AWS_CONFIG_FILE", config.to_str().unwrap()),
            ("AWS_SHARED_CREDENTIALS_FILE", credentials.to_str().unwrap()),
        ],
        async |home| {
            write_config(home, "[profile not-this-one]");
            let profiles = AwsProfiles::default().list().await.unwrap();
            let names: Vec<_> = profiles.iter().map(|profile| &profile.name).collect();
            assert_eq!(names, ["from-config", "from-credentials"]);
        },
    );
}

#[test]
fn without_any_files_there_are_no_profiles() {
    in_own_process(
        "profiles::without_any_files_there_are_no_profiles",
        &[],
        async |_| {
            assert_eq!(AwsProfiles::default().list().await, Ok(Vec::new()));
        },
    );
}
