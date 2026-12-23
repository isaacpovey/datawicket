use std::{fs, time::Duration};

use datawicket_aws::{AwsError, AwsProfiles, AwsSession, ProfileFault};

use crate::{
    own_process::in_own_process,
    support::{HANGS, TestFiles, started_process, wait_until_gone, write_config, write_program},
};

const CONFIG: &str = "
[profile shop]
sso_session = shop
sso_account_id = 111122223333
sso_role_name = Reader

[sso-session shop]
sso_region = us-east-1
sso_start_url = https://shop.example.com/start

[profile role]
role_arn = arn:aws:iam::111122223333:role/Reader
source_profile = shop
";

async fn sign_in(profile: &str) -> Result<(), AwsError> {
    let session = AwsSession {
        profiles: AwsProfiles::default(),
    };
    session.sign_in(profile).await
}

#[test]
fn signs_in_to_the_profile_that_has_the_sso_settings() {
    in_own_process(
        "sign_in::signs_in_to_the_profile_that_has_the_sso_settings",
        &[],
        async |home| {
            write_config(home, CONFIG);
            write_program(&home.join("bin/aws"), "echo \"$@\" >> \"$HOME/arguments\"");
            sign_in("shop").await.unwrap();
            sign_in("role").await.unwrap();
            assert_eq!(
                fs::read_to_string(home.join("arguments")).unwrap(),
                "sso login --profile shop\nsso login --profile shop\n"
            );
        },
    );
}

#[test]
fn the_command_reads_the_same_files() {
    in_own_process(
        "sign_in::the_command_reads_the_same_files",
        &[],
        async |home| {
            write_config(home, "[profile shop]\nregion = us-east-1");
            write_program(
                &home.join("bin/aws"),
                "cat \"$AWS_CONFIG_FILE\" \"$AWS_SHARED_CREDENTIALS_FILE\" > \"$HOME/read\"",
            );
            let files = TestFiles::new(CONFIG, "[other]\n");
            files.session().sign_in("shop").await.unwrap();
            assert_eq!(
                fs::read_to_string(home.join("read")).unwrap(),
                format!("{CONFIG}[other]\n")
            );
        },
    );
}

#[test]
fn a_sign_in_that_fails_says_so() {
    in_own_process("sign_in::a_sign_in_that_fails_says_so", &[], async |home| {
        write_config(home, CONFIG);
        write_program(&home.join("bin/aws"), "exit 255");
        assert_eq!(
            sign_in("shop").await,
            Err(AwsError::SignInFailed {
                profile: "shop".into()
            })
        );
        assert_eq!(
            sign_in("not-there").await,
            Err(AwsError::Broken {
                profile: "not-there".into(),
                fault: ProfileFault::Missing
            })
        );
    });
}

#[test]
fn cancelling_stops_the_command() {
    in_own_process("sign_in::cancelling_stops_the_command", &[], async |home| {
        write_config(home, CONFIG);
        write_program(&home.join("bin/aws"), HANGS);
        let waiting = tokio::spawn(sign_in("shop"));
        let pid = started_process(home).await;
        waiting.abort();
        wait_until_gone(&pid).await;
    });
}

#[test]
fn an_unfinished_sign_in_is_stopped_after_five_minutes() {
    in_own_process(
        "sign_in::an_unfinished_sign_in_is_stopped_after_five_minutes",
        &[],
        async |home| {
            write_config(home, CONFIG);
            write_program(&home.join("bin/aws"), HANGS);
            let waiting = tokio::spawn(sign_in("shop"));
            let pid = started_process(home).await;
            // With nothing else to do, a paused clock jumps to the time limit.
            tokio::time::pause();
            let result = waiting.await.unwrap();
            tokio::time::resume();
            assert_eq!(
                result,
                Err(AwsError::SignInTimedOut(Duration::from_secs(300)))
            );
            wait_until_gone(&pid).await;
        },
    );
}
