use datawicket_aws::{AwsProfiles, AwsSession, ProfileFault, SessionState};
use datawicket_core::engine::{Credentials, EngineError};
use time::macros::datetime;

use crate::{
    own_process::in_own_process,
    server::{Answer, Answers, FakeAws, SSO_KEYS, STS_KEYS},
    support::{
        FUTURE, SHOP_SESSION_TOKEN, START_URL, START_URL_TOKEN, credentials_for, write_config,
        write_sso_token,
    },
};

const PROFILES: [&str; 3] = ["session", "start-url", "role"];

fn config(endpoint: &str) -> String {
    format!(
        "
[profile session]
sso_session = shop
sso_account_id = 111122223333
sso_role_name = Reader
endpoint_url = {endpoint}

[sso-session shop]
sso_region = us-east-1
sso_start_url = {START_URL}

[profile start-url]
sso_start_url = {START_URL}
sso_region = us-east-1
sso_account_id = 111122223333
sso_role_name = Reader
endpoint_url = {endpoint}

[profile role]
role_arn = arn:aws:iam::111122223333:role/Reader
source_profile = session
endpoint_url = {endpoint}
"
    )
}

async fn check(profile: &str) -> SessionState {
    let session = AwsSession {
        profiles: AwsProfiles::default(),
    };
    session.check(profile).await
}

fn answers(sso: Answer) -> Answers {
    Answers { sso, sts: STS_KEYS }
}

#[test]
fn a_signed_in_session_is_valid_until_its_keys_expire() {
    in_own_process(
        "session::a_signed_in_session_is_valid_until_its_keys_expire",
        &[],
        async |home| {
            let aws = FakeAws::start(answers(SSO_KEYS)).await;
            write_config(home, &config(&aws.url));
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);
            write_sso_token(home, START_URL_TOKEN, FUTURE);
            for profile in PROFILES {
                assert_eq!(
                    check(profile).await,
                    SessionState::Valid {
                        expires_at: Some(datetime!(2100-01-01 0:00 UTC))
                    }
                );
            }
        },
    );
}

#[test]
fn an_expired_session_is_told_apart_everywhere() {
    in_own_process(
        "session::an_expired_session_is_told_apart_everywhere",
        &[],
        async |home| {
            let aws = FakeAws::start(answers(SSO_KEYS)).await;
            write_config(home, &config(&aws.url));
            write_sso_token(home, SHOP_SESSION_TOKEN, "2020-01-01T00:00:00Z");
            write_sso_token(home, START_URL_TOKEN, "2020-01-01T00:00:00Z");
            for profile in PROFILES {
                assert_eq!(check(profile).await, SessionState::Expired);

                let expired = EngineError::AwsSessionExpired {
                    profile: profile.into(),
                };
                let credentials = credentials_for(&AwsProfiles::default(), profile);
                assert_eq!(credentials.password().await.unwrap_err(), expired);
                assert_eq!(credentials.aws_keys().await.unwrap_err(), expired);
            }
            assert!(aws.requests().is_empty());
        },
    );
}

#[test]
fn never_having_signed_in_counts_as_expired() {
    in_own_process(
        "session::never_having_signed_in_counts_as_expired",
        &[],
        async |home| {
            write_config(home, &config("http://127.0.0.1:1"));
            for profile in PROFILES {
                assert_eq!(check(profile).await, SessionState::Expired);
            }
        },
    );
}

#[test]
fn a_session_aws_ended_early_counts_as_expired() {
    in_own_process(
        "session::a_session_aws_ended_early_counts_as_expired",
        &[],
        async |home| {
            let aws = FakeAws::start(answers(Answer {
                status: "401 Unauthorized\r\nx-amzn-errortype: UnauthorizedException",
                body: r#"{"message": "Session token not found or invalid"}"#,
            }))
            .await;
            write_config(home, &config(&aws.url));
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);
            for profile in ["session", "role"] {
                assert_eq!(check(profile).await, SessionState::Expired);
            }
        },
    );
}

#[test]
fn a_refusal_is_not_an_expired_session() {
    in_own_process(
        "session::a_refusal_is_not_an_expired_session",
        &[],
        async |home| {
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);
            let sso_refuses = FakeAws::start(answers(Answer {
                status: "403 Forbidden\r\nx-amzn-errortype: ForbiddenException",
                body: r#"{"message": "No access"}"#,
            }))
            .await;
            let sts_refuses = FakeAws::start(Answers {
                sso: SSO_KEYS,
                sts: Answer {
                    status: "403 Forbidden",
                    body: "<ErrorResponse><Error><Code>AccessDenied</Code></Error></ErrorResponse>",
                },
            })
            .await;
            for (aws, profile) in [(sso_refuses, "session"), (sts_refuses, "role")] {
                write_config(home, &config(&aws.url));
                assert_eq!(
                    check(profile).await,
                    SessionState::Broken(ProfileFault::NoKeys)
                );
            }
        },
    );
}

#[test]
fn being_offline_is_not_an_expired_session() {
    in_own_process(
        "session::being_offline_is_not_an_expired_session",
        &[],
        async |home| {
            write_config(home, &config("http://127.0.0.1:1"));
            write_sso_token(home, SHOP_SESSION_TOKEN, FUTURE);
            for profile in ["session", "role"] {
                assert_eq!(
                    check(profile).await,
                    SessionState::Broken(ProfileFault::NoKeys)
                );
            }
        },
    );
}
