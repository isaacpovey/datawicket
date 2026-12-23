use std::{
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use datawicket_link::connect_to_app;

/// Must match the app bundle, or `open` cannot find it.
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
    #[error("copying messages failed: {0}")]
    Copy(#[from] io::Error),
}

fn main() -> ExitCode {
    match reach_app().and_then(|app| Ok(copy_both_ways(app)?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Standard output belongs to the agent's protocol. There is nowhere left to report
            // that standard error is closed too.
            writeln!(io::stderr(), "{error}").ok();
            ExitCode::FAILURE
        }
    }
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
