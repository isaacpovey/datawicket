use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use datawicket_aws::{AwsCredentials, AwsFiles, AwsProfiles, AwsSession};
use datawicket_core::connection::{HostPort, Target};
use tempfile::TempDir;
use tokio::time::sleep;

/// `printf shop | shasum`, where the SDK looks for the token of `[sso-session shop]`.
pub const SHOP_SESSION_TOKEN: &str = "5042d146667518a1a5017644946b8650aafca44c";

/// The same for a profile with only this `sso_start_url`.
pub const START_URL: &str = "https://shop.example.com/start";
pub const START_URL_TOKEN: &str = "7289a44a0a4f904939e573611e6591a828620886";

pub const FUTURE: &str = "2100-01-01T00:00:00Z";

pub struct TestFiles {
    pub config: PathBuf,
    pub profiles: AwsProfiles,
    _directory: TempDir,
}

impl TestFiles {
    pub fn new(config: &str, credentials: &str) -> Self {
        let directory = TempDir::new().unwrap();
        let files = AwsFiles {
            config: directory.path().join("config"),
            credentials: directory.path().join("credentials"),
        };
        fs::write(&files.config, config).unwrap();
        fs::write(&files.credentials, credentials).unwrap();
        Self {
            config: files.config.clone(),
            profiles: AwsProfiles::in_files(files),
            _directory: directory,
        }
    }

    pub fn session(&self) -> AwsSession {
        AwsSession {
            profiles: self.profiles.clone(),
        }
    }
}

pub fn write_config(home: &Path, config: &str) {
    let directory = home.join(".aws");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("config"), config).unwrap();
}

pub fn write_sso_token(home: &Path, name: &str, expires_at: &str) {
    let directory = home.join(".aws/sso/cache");
    fs::create_dir_all(&directory).unwrap();
    let token = format!(r#"{{"accessToken": "sso-token", "expiresAt": "{expires_at}"}}"#);
    fs::write(directory.join(name).with_extension("json"), token).unwrap();
}

pub fn write_program(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A program that says it started and then never ends.
pub const HANGS: &str = "echo $$ > \"$HOME/pid\"\nexec sleep 600";

/// The process id of a program that [`HANGS`].
pub async fn started_process(home: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let pid = fs::read_to_string(home.join("pid")).unwrap_or_default();
        if pid.ends_with('\n') {
            return pid.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "the process did not start");
        sleep(Duration::from_millis(10)).await;
    }
}

pub async fn wait_until_gone(pid: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(pid) {
        assert!(Instant::now() < deadline, "the process still runs");
        sleep(Duration::from_millis(10)).await;
    }
}

fn is_running(pid: &str) -> bool {
    let output = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let state = String::from_utf8(output.stdout).unwrap();
    !state.trim().is_empty() && !state.starts_with('Z')
}

pub fn credentials_for(profiles: &AwsProfiles, profile: &str) -> AwsCredentials {
    AwsCredentials {
        profiles: profiles.clone(),
        profile: profile.into(),
        region: None,
        target: Target {
            hosts: vec![HostPort {
                host: "shop.abc.us-east-1.rds.amazonaws.com".into(),
                port: 5432,
            }],
            reader: None,
            discover_hosts: false,
            user: Some("reader".into()),
            database: None,
            options: Vec::new(),
        },
    }
}
