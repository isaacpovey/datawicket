use std::{
    env, io,
    os::{fd::OwnedFd, unix::net::UnixStream as StdStream},
    path::{Path, PathBuf},
    process::Stdio,
};

use tokio::{
    net::UnixStream,
    process::{Child, ChildStdin, Command},
    sync::SemaphorePermit,
    time::{sleep, timeout},
};

use crate::{
    error::StartError,
    limits::{EXIT_GRACE, KILL_GRACE},
};

/// Where to find the program, and what to expect of it.
pub(crate) struct InstalledProgram {
    pub path: PathBuf,
    pub sandbox: SandboxNeed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SandboxNeed {
    Required,
    /// What cargo builds is not signed for the sandbox.
    Optional,
}

const PROGRAM_NAME: &str = "datawicket-script";

/// The program that runs one script. It is killed when this is dropped.
pub(crate) struct ScriptProgram {
    process: Child,
    /// Nothing is ever written to it. The program ends when it closes, so when the app is gone.
    _lifeline: Option<ChildStdin>,
}

impl ScriptProgram {
    /// Starts it with an empty environment, and the socket as its standard output.
    pub fn start(path: &Path) -> Result<(Self, UnixStream), StartError> {
        let failed = |error: io::Error| {
            if error.kind() == io::ErrorKind::NotFound {
                StartError::Missing
            } else {
                StartError::Failed
            }
        };
        let (ours, theirs) = StdStream::pair().map_err(failed)?;
        ours.set_nonblocking(true).map_err(failed)?;
        let ours = UnixStream::from_std(ours).map_err(failed)?;
        let mut process = Command::new(path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(theirs))
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(failed)?;
        // Waiting for the process would close it
        let _lifeline = process.stdin.take();
        Ok((Self { process, _lifeline }, ours))
    }

    /// Returns some time after the program ended by itself. What it said last is normally
    /// read by then, and the end of the socket seen. That end is missing when another program
    /// of the app inherited the socket.
    pub async fn until_long_gone(&mut self) {
        // An error means that there is no such process any more
        drop(self.process.wait().await);
        sleep(EXIT_GRACE).await;
    }

    /// Kills it. It keeps its `slot` until it is gone, which this waits for only a moment.
    pub async fn end(mut self, slot: SemaphorePermit<'static>) {
        let ending = tokio::spawn(async move {
            // Both fail only when it is gone already
            drop(self.process.start_kill());
            drop(self.process.wait().await);
            drop(slot);
        });
        drop(timeout(KILL_GRACE, ending).await);
    }
}

/// Next to the app. Cargo puts tests in folders below the one that holds programs.
pub(crate) fn installed_program() -> Result<InstalledProgram, StartError> {
    let app = env::current_exe().or(Err(StartError::Failed))?;
    if cfg!(debug_assertions) {
        return app
            .ancestors()
            .map(|folder| folder.join(PROGRAM_NAME))
            .find(|program| program.is_file())
            .map(|path| InstalledProgram {
                path,
                sandbox: SandboxNeed::Optional,
            })
            .ok_or(StartError::Missing);
    }
    Ok(InstalledProgram {
        path: app.with_file_name(PROGRAM_NAME),
        sandbox: SandboxNeed::Required,
    })
}
