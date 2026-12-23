//! Prints whether an AWS profile is signed in, and the length of an RDS token made with it.
//! Usage: `cargo run -p datawicket-aws --example token -- <profile>`

use std::{env, error::Error, io::Write};

use datawicket_aws::{AwsProfiles, AwsSession, RdsTokens, SessionState, TokenRequest};
use secrecy::ExposeSecret;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let profile = env::args()
        .nth(1)
        .ok_or("give the name of an AWS profile")?;
    let profiles = AwsProfiles::default();
    let session = AwsSession {
        profiles: profiles.clone(),
    };
    let state = session.check(&profile).await;
    let mut out = std::io::stdout();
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
