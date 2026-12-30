use std::{
    env,
    ffi::OsString,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

use crate::{Install, InstallError};

const LONGEST_RUN: Duration = Duration::from_secs(30);
const BETWEEN_LOOKS: Duration = Duration::from_millis(20);
const MOST_OUTPUT: u64 = 64 * 1024;

/// Where these programs keep their config when it is not in the home folder. The user is shown
/// the file in the home folder, so that is the one to change.
const OTHER_FOLDERS: [&str; 2] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME"];

/// The command of an agent program.
#[derive(Debug)]
pub(crate) struct Program {
    /// Absolute, so that what runs is what was shown.
    path: PathBuf,
    home: PathBuf,
    /// The folder it uses instead of the one in `home`, and the variable that says so.
    folder: Option<(&'static str, PathBuf)>,
}

struct Ended {
    status: ExitStatus,
    complaint: String,
}

impl Program {
    pub(crate) fn find((program, install): (&Path, &Install)) -> Result<Self, InstallError> {
        let path = if program.is_absolute() {
            Some(program.to_owned())
        } else {
            // With a folder in it, it would depend on where this was started.
            let is_name = program.components().count() == 1;
            let candidates = search_path().into_iter().map(|folder| folder.join(program));
            candidates.filter(|_| is_name).find(|path| can_run(path))
        };
        Ok(Self {
            path: path.ok_or_else(|| InstallError::NotFound(program.to_owned()))?,
            home: install.home.clone(),
            folder: None,
        })
    }

    pub(crate) fn with(self, (variable, folder): (&'static str, &Path)) -> Self {
        Self {
            folder: Some((variable, folder.to_owned())),
            ..self
        }
    }

    /// As it would be typed.
    pub(crate) fn typed(&self, arguments: &[String]) -> Result<String, InstallError> {
        let as_text = |path: &Path| {
            let text = path.to_str().map(str::to_owned);
            text.ok_or_else(|| InstallError::Path(path.to_owned()))
        };
        let folder = match &self.folder {
            Some((variable, folder)) => {
                vec!["env".to_owned(), format!("{variable}={}", as_text(folder)?)]
            }
            None => vec![],
        };
        let words = [folder, vec![as_text(&self.path)?], arguments.to_vec()].concat();
        shlex::try_join(words.iter().map(String::as_str))
            .or(Err(InstallError::Path(self.path.clone())))
    }

    /// Installed with npm, these programs are scripts that look for the `node` next to them. An
    /// app that was opened from Finder does not have that folder in its own `PATH`.
    fn folders(&self) -> Result<OsString, InstallError> {
        let own = self.path.parent().map(Path::to_owned);
        let folders = own.into_iter().chain(search_path());
        env::join_paths(folders).or(Err(InstallError::Path(self.path.clone())))
    }

    pub(crate) fn run(&self, arguments: &[String]) -> Result<(), InstallError> {
        let ended = self.output(arguments)?;
        match ended.status.success() {
            true => Ok(()),
            false => Err(InstallError::Refused(ended.complaint)),
        }
    }

    fn output(&self, arguments: &[String]) -> Result<Ended, InstallError> {
        let failed = |error| InstallError::NotStarted {
            program: self.path.clone(),
            error,
        };
        let took_too_long = || InstallError::TookTooLong(self.path.clone());
        let mut command = Command::new(&self.path);
        for folder in OTHER_FOLDERS {
            command.env_remove(folder);
        }
        let mut child = command
            .args(arguments)
            .env("HOME", &self.home)
            .envs(
                self.folder
                    .iter()
                    .map(|(variable, folder)| (variable, folder)),
            )
            .env("PATH", self.folders()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let complaint = child.stderr.take().map(read_in_background);
        let deadline = Instant::now() + LONGEST_RUN;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(failed)? {
                break status;
            }
            if Instant::now() > deadline {
                child.kill().map_err(failed)?;
                child.wait().map_err(failed)?;
                return Err(took_too_long());
            }
            thread::sleep(BETWEEN_LOOKS);
        };
        // Something that it started can still hold this open.
        let left = deadline.saturating_duration_since(Instant::now());
        let complaint = complaint.and_then(|text| text.recv_timeout(left).ok());
        Ok(Ended {
            status,
            complaint: complaint.ok_or_else(took_too_long)?,
        })
    }
}

/// Without what depends on where this was started, where anybody could have put a program.
fn search_path() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let folders = env::split_paths(&path);
    folders.filter(|folder| folder.is_absolute()).collect()
}

fn can_run(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

fn read_in_background(from: impl Read + Send + 'static) -> Receiver<String> {
    let (sender, text) = channel();
    thread::spawn(move || {
        let mut bytes = vec![];
        // What was read before it failed still says something.
        from.take(MOST_OUTPUT).read_to_end(&mut bytes).ok();
        sender.send(String::from_utf8_lossy(&bytes).into_owned())
    });
    text
}
