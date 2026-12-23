//! Prints whether an AWS profile is signed in, and the length of an RDS token made with it.
//! Usage: `cargo run -p datawicket-aws --example token -- <profile>`

use std::{
    env,
    io::{self, Write},
};

use datawicket_aws::{AwsError, AwsProfiles, AwsSession, RdsTokens, SessionState, TokenRequest};
use secrecy::ExposeSecret;

#[derive(Debug, thiserror::Error)]
enum TokenError {
    #[error("give the name of an AWS profile")]
    NoProfile,
    #[error(transparent)]
    Aws(#[from] AwsError),
    #[error("cannot print")]
    Print(#[from] io::Error),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), TokenError> {
    let profile = env::args().nth(1).ok_or(TokenError::NoProfile)?;
    let profiles = AwsProfiles::default();
    let session = AwsSession {
        profiles: profiles.clone(),
    };
    let state = session.check(&profile).await;
    let mut out = io::stdout();
    writeln!(out, "session: {state:?}")?;
    if let SessionState::Valid { .. } = state {
        let token = RdsTokens { profiles }
            .sign(TokenRequest {
                host: "shop.example.us-east-1.rds.amazonaws.com",
                port: 5432,
                user: "reader",
                profile: &profile,
                region: None,
            })
            .await?;
        writeln!(out, "token length: {}", token.expose_secret().len())?;
    }
    Ok(())
}
