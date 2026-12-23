use std::process::Stdio;

use aws_credential_types::Credentials;
use secrecy::{ExposeSecret, ExposeSecretMut, SecretBox, SecretString};
use serde::Deserialize;
use time::{OffsetDateTime, serde::rfc3339};
use tokio::{io::AsyncReadExt, process::Command};

use crate::{error::ProfileFault, tool::locate};

const OUTPUT_LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessKeys {
    version: u8,
    access_key_id: String,
    secret_access_key: SecretString,
    session_token: Option<SecretString>,
    #[serde(default, with = "rfc3339::option")]
    expiration: Option<OffsetDateTime>,
}

impl ProcessKeys {
    fn are_usable(&self, now: OffsetDateTime) -> bool {
        self.version == 1
            && !self.access_key_id.is_empty()
            && !self.secret_access_key.expose_secret().is_empty()
            && self.expiration.is_none_or(|end| end > now)
    }
}

/// Splits the command into arguments and uses no shell, like the `aws` command. The caller sets
/// the time limit: dropping the future stops the process.
pub(crate) async fn run_credential_process(command: &str) -> Result<Credentials, ProfileFault> {
    let words = shlex::split(command).ok_or(ProfileFault::Settings)?;
    let (program, arguments) = words.split_first().ok_or(ProfileFault::Settings)?;
    let mut process = Command::new(locate(program).ok_or(ProfileFault::Process)?)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .or(Err(ProfileFault::Process))?;
    let mut stdout = process
        .stdout
        .take()
        .ok_or(ProfileFault::Process)?
        .take(OUTPUT_LIMIT);
    let mut output = SecretBox::new(Box::new(Vec::new()));
    stdout
        .read_to_end(output.expose_secret_mut())
        .await
        .or(Err(ProfileFault::Process))?;
    if stdout.limit() == 0 {
        return Err(ProfileFault::Process);
    }
    match process.wait().await {
        Ok(status) if status.success() => {
            usable_keys(&output, OffsetDateTime::now_utc()).ok_or(ProfileFault::Process)
        }
        _ => Err(ProfileFault::Process),
    }
}

/// The parser's error can quote the output, so it is dropped here.
fn usable_keys(output: &SecretBox<Vec<u8>>, now: OffsetDateTime) -> Option<Credentials> {
    let keys: ProcessKeys = serde_json::from_slice(output.expose_secret()).ok()?;
    if !keys.are_usable(now) {
        return None;
    }
    Some(Credentials::new(
        keys.access_key_id,
        keys.secret_access_key.expose_secret(),
        keys.session_token
            .map(|token| token.expose_secret().to_owned()),
        keys.expiration.map(Into::into),
        "credential_process",
    ))
}
