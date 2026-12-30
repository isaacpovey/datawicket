use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use datawicket_link::connect_to_app;
use datawicket_mcp::{AgentProgram, ClaudeProfile, Install, InstallError, Plan};

/// Must match `packaging/app.toml`, or `open` cannot find the app.
const BUNDLE_ID: &str = "io.github.isaacpovey.datawicket";
const LONGEST_START: Duration = Duration::from_secs(10);
const BETWEEN_ATTEMPTS: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
enum BridgeError {
    #[error("the DataWicket app could not be reached: {0}")]
    Connect(#[source] io::Error),
    #[error("the DataWicket app is not installed or could not be started")]
    NotStarted,
    #[error("the DataWicket app started but did not answer")]
    NoAnswer,
    #[error("usage: datawicket-mcp [--install claude|codex|cursor]")]
    Usage,
    #[error("there is no home folder")]
    NoHome,
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("reading or writing failed: {0}")]
    Io(#[from] io::Error),
}

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    let ended = match &*arguments {
        [] => reach_app().and_then(|app| Ok(copy_both_ways(app)?)),
        [install, agent] if install == "--install" => ask_and_install(agent),
        _ => Err(BridgeError::Usage),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Standard output belongs to the agent's protocol. There is nowhere left to report
            // that standard error is closed too.
            writeln!(io::stderr(), "{error}").ok();
            ExitCode::FAILURE
        }
    }
}

fn ask_and_install(agent: &OsStr) -> Result<(), BridgeError> {
    let agent = match agent.to_str() {
        Some("claude") => AgentProgram::Claude {
            program: "claude".into(),
            profile: ClaudeProfile::Usual,
        },
        Some("codex") => AgentProgram::Codex {
            program: "codex".into(),
        },
        Some("cursor") => AgentProgram::Cursor,
        Some(_) | None => return Err(BridgeError::Usage),
    };
    let install = Install {
        agent,
        // Homebrew starts it through a link. The app writes down where it really is, and both have
        // to agree.
        bridge: env::current_exe()?.canonicalize()?,
        home: env::home_dir().ok_or(BridgeError::NoHome)?,
    };
    let mut out = io::stdout();
    let change = match install.plan()? {
        Plan::AlreadyInstalled => {
            return Ok(writeln!(
                out,
                "DataWicket is there already. Nothing was changed."
            )?);
        }
        Plan::Change(change) => change,
    };
    write!(out, "{}\n\nGo on? [y/N] ", change.description)?;
    out.flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    match answer.trim() {
        "y" | "Y" | "yes" => {
            change.apply()?;
            writeln!(out, "Done. Start the agent again to use DataWicket.")?;
        }
        _ => writeln!(out, "Nothing was changed.")?,
    }
    Ok(())
}

fn reach_app() -> Result<UnixStream, BridgeError> {
    // `open` also brings up a window of an app that is already running, so ask only when
    // nothing listens.
    if let Some(app) = connect_to_app().map_err(BridgeError::Connect)? {
        return Ok(app);
    }
    start_app()?;
    let deadline = Instant::now() + LONGEST_START;
    while Instant::now() < deadline {
        if let Some(app) = connect_to_app().map_err(BridgeError::Connect)? {
            return Ok(app);
        }
        thread::sleep(BETWEEN_ATTEMPTS);
    }
    Err(BridgeError::NoAnswer)
}

/// `open` hands its environment on to the app, and this one belongs to the agent.
fn start_app() -> Result<(), BridgeError> {
    let opened = Command::new("/usr/bin/open")
        .args(["-g", "-b", BUNDLE_ID, "--args", "--background"])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match opened {
        Ok(status) if status.success() => Ok(()),
        Ok(_) | Err(_) => Err(BridgeError::NotStarted),
    }
}

/// Ends as soon as one side does. The other copy is still waiting then, and stops when the
/// process exits.
fn copy_both_ways(app: UnixStream) -> io::Result<()> {
    let mut from_agent = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut to_agent = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let mut to_app = app.try_clone()?;
    let mut from_app = app;
    let (ended, first_to_end) = mpsc::channel();
    let also_ended = ended.clone();
    thread::spawn(move || also_ended.send(io::copy(&mut from_agent, &mut to_app)));
    thread::spawn(move || ended.send(io::copy(&mut from_app, &mut to_agent)));
    first_to_end.recv().map_err(io::Error::other)??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use datawicket_core::APP_NAME;

    use super::*;

    #[test]
    fn one_name_and_id_are_used_everywhere() {
        let app: toml::Table = include_str!("../../../packaging/app.toml").parse().unwrap();
        assert_eq!(app["bundle_id"].as_str(), Some(BUNDLE_ID));
        assert_eq!(app["name"].as_str(), Some(APP_NAME));
        let script = include_str!("../../js/sandbox/Info.plist");
        assert!(script.contains(&format!("<string>{BUNDLE_ID}.script-development</string>")));
    }
}
