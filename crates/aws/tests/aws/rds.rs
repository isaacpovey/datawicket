// Adapted from dbflux crates/dbflux_aws/src/rds_iam.rs and
// crates/dbflux_driver_postgres/src/driver/rds_iam_profile.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use datawicket_aws::{AwsError, RdsTokens, TokenRequest, region_of};
use datawicket_core::engine::{Credentials, EngineError};
use secrecy::ExposeSecret;

use crate::support::{TestFiles, credentials_for};

const CREDENTIALS: &str = "
[shop]
aws_access_key_id = EXAMPLE
aws_secret_access_key = test-only
aws_session_token = session
region = eu-central-1

[no-region]
aws_access_key_id = EXAMPLE
aws_secret_access_key = test-only
";

const REQUEST: TokenRequest<'_> = TokenRequest {
    host: "private.example",
    port: 5433,
    user: "reader+one & two",
    profile: "shop",
    region: Some("us-west-2"),
};

async fn sign(request: TokenRequest<'_>) -> Result<String, AwsError> {
    let files = TestFiles::new("", CREDENTIALS);
    let tokens = RdsTokens {
        profiles: files.profiles.clone(),
    };
    let token = tokens.sign(request).await?;
    Ok(token.expose_secret().to_owned())
}

#[tokio::test]
async fn signs_the_real_port_and_encodes_the_database_user() {
    let token = sign(REQUEST).await.unwrap();
    assert!(
        token.starts_with("private.example:5433/?Action=connect&DBUser=reader%2Bone%20%26%20two&")
    );
    assert!(token.contains("%2Fus-west-2%2Frds-db%2Faws4_request"));
    assert!(token.contains("X-Amz-Expires=900"));
    assert!(token.contains("X-Amz-Security-Token=session"));
}

#[tokio::test]
async fn the_region_comes_from_the_request_then_the_host_then_the_profile() {
    let rds = "shop.abc.ap-southeast-2.rds.amazonaws.com";
    for (region, host, signed_for) in [
        (Some("us-west-2"), rds, "us-west-2"),
        (None, rds, "ap-southeast-2"),
        (None, "db.example", "eu-central-1"),
    ] {
        let request = TokenRequest {
            host,
            region,
            ..REQUEST
        };
        let token = sign(request).await.unwrap();
        assert!(token.contains(&format!("%2F{signed_for}%2Frds-db")));
    }
    let request = TokenRequest {
        profile: "no-region",
        region: None,
        ..REQUEST
    };
    assert_eq!(sign(request).await, Err(AwsError::MissingRegion));
}

#[test]
fn finds_the_region_in_an_rds_host_name() {
    for (host, region) in [
        ("Shop.xyz.EU-WEST-1.RDS.AMAZONAWS.COM", Some("eu-west-1")),
        (
            "shop.xyz.us-gov-west-1.rds.amazonaws.com",
            Some("us-gov-west-1"),
        ),
        (
            "shop.xyz.rds.cn-north-1.amazonaws.com.cn",
            Some("cn-north-1"),
        ),
        ("db.internal.example", None),
        ("rds.amazonaws.com", None),
        ("shop.eu-west-1.rds.amazonaws.com.evil.example", None),
    ] {
        assert_eq!(region_of(host).as_deref(), region, "{host}");
    }
}

#[tokio::test]
async fn credentials_give_a_token_for_the_target_and_the_profile_keys() {
    let files = TestFiles::new("", CREDENTIALS);
    let mut credentials = credentials_for(&files.profiles, "shop");
    let token = credentials.password().await.unwrap();
    assert!(
        token.expose_secret().starts_with(
            "shop.abc.us-east-1.rds.amazonaws.com:5432/?Action=connect&DBUser=reader&"
        )
    );

    let keys = credentials.aws_keys().await.unwrap();
    assert_eq!(keys.access_key_id, "EXAMPLE");
    assert_eq!(keys.secret_access_key.expose_secret(), "test-only");
    assert_eq!(keys.session_token.unwrap().expose_secret(), "session");
    assert_eq!(keys.expires_at, None);

    credentials.target.user = None;
    assert!(matches!(
        credentials.password().await,
        Err(EngineError::Unsupported(_))
    ));
}
