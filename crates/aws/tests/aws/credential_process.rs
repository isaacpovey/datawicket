use std::{fs, path::Path};

use datawicket_aws::{AwsError, AwsProfiles, ProfileFault};
use secrecy::ExposeSecret;
use time::macros::datetime;

use crate::{
    own_process::in_own_process,
    support::{HANGS, started_process, wait_until_gone, write_config, write_program},
};

const KEYS: &str = r#"{"Version": 1, "AccessKeyId": "PROCESSKEY",
"SecretAccessKey": "process-secret", "SessionToken": "process-session",
"Expiration": "2100-01-01T00:00:00Z"}"#;

fn profiles_with(home: &Path, command: &str) -> AwsProfiles {
    write_config(
        home,
        &format!("[profile shop]\ncredential_process = {command}"),
    );
    AwsProfiles::default()
}

fn broken(fault: ProfileFault) -> AwsError {
    AwsError::Broken {
        profile: "shop".into(),
        fault,
    }
}

#[test]
fn takes_keys_from_a_command_without_a_shell() {
    in_own_process(
        "credential_process::takes_keys_from_a_command_without_a_shell",
        &[],
        async |home| {
            write_program(
                &home.join("bin/keys"),
                &format!("printf '%s\\n' \"$@\" > \"$HOME/arguments\"\necho '{KEYS}'"),
            );
            let profiles = profiles_with(home, "keys --for \"my shop\" $HOME | sh");
            let keys = profiles.profile_keys("shop").await.unwrap();
            assert_eq!(keys.access_key_id, "PROCESSKEY");
            assert_eq!(keys.secret_access_key.expose_secret(), "process-secret");
            assert_eq!(
                keys.session_token.unwrap().expose_secret(),
                "process-session"
            );
            assert_eq!(keys.expires_at, Some(datetime!(2100-01-01 0:00 UTC)));
            let arguments = fs::read_to_string(home.join("arguments")).unwrap();
            assert_eq!(arguments, "--for\nmy shop\n$HOME\n|\nsh\n");
        },
    );
}

#[test]
fn a_command_without_usable_keys_leaves_nothing_of_its_output() {
    in_own_process(
        "credential_process::a_command_without_usable_keys_leaves_nothing_of_its_output",
        &[],
        async |home| {
            for script in [
                format!("echo '{KEYS}'; echo process-secret >&2; exit 1"),
                "echo process-secret".into(),
                r#"echo '{"Version": 1, "AccessKeyId": "process-secret"}'"#.into(),
                format!(
                    "echo '{}'",
                    KEYS.replace("\"Version\": 1", "\"Version\": 2")
                ),
                format!("echo '{}'", KEYS.replace("2100", "2020")),
                format!("echo '{}'", KEYS.replace("PROCESSKEY", "")),
                format!("echo '{}'", KEYS.replace("process-secret", "")),
                format!("trap '' PIPE; echo '{KEYS}'; while :; do echo '   '; done"),
            ] {
                write_program(&home.join("bin/keys"), &script);
                let profiles = profiles_with(home, "keys");
                let error = profiles.profile_keys("shop").await.unwrap_err();
                assert_eq!(error, broken(ProfileFault::Process), "{script}");
            }
            for (command, fault) in [
                ("not-installed", ProfileFault::Process),
                ("keys \"unfinished", ProfileFault::Settings),
            ] {
                let keys = profiles_with(home, command).profile_keys("shop").await;
                assert_eq!(keys.unwrap_err(), broken(fault));
            }
        },
    );
}

#[test]
fn a_command_that_never_answers_is_stopped() {
    in_own_process(
        "credential_process::a_command_that_never_answers_is_stopped",
        &[],
        async |home| {
            write_program(&home.join("bin/keys"), HANGS);
            let profiles = profiles_with(home, "keys");
            let keys = tokio::spawn(async move { profiles.profile_keys("shop").await });
            let pid = started_process(home).await;
            // With nothing else to do, a paused clock jumps to the time limit.
            tokio::time::pause();
            let error = keys.await.unwrap().unwrap_err();
            tokio::time::resume();
            assert_eq!(error, broken(ProfileFault::TimedOut));
            wait_until_gone(&pid).await;
        },
    );
}
