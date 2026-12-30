//! Adds DataWicket to the MCP servers of an agent program. For the app, and for
//! `datawicket-mcp --install`.

mod command;
mod config;
mod cursor;
mod discovery;
mod program;

use std::{
    io,
    path::{Path, PathBuf},
};

use datawicket_core::text::escape_controls;

pub use self::discovery::{ClaudeProfile, T3Code};
use self::{command::Commands, cursor::Edit, program::Program};

const SERVER_NAME: &str = "datawicket";

/// Claude Code and Codex have a command for this, which knows its own file and does not get in the
/// way of a copy that is running. Cursor has only the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentProgram {
    Claude {
        /// Where `claude` is. Its name alone is looked up in `PATH`, which an app that was opened
        /// from Finder cannot rely on.
        program: PathBuf,
        profile: ClaudeProfile,
    },
    Codex {
        program: PathBuf,
    },
    Cursor,
}

#[derive(Debug, Clone)]
pub struct Install {
    pub agent: AgentProgram,
    /// The absolute path of `datawicket-mcp`.
    pub bridge: PathBuf,
    /// The user's home folder.
    pub home: PathBuf,
}

#[derive(Debug)]
pub enum Plan {
    AlreadyInstalled,
    Change(Box<Change>),
}

/// Nothing is written and no program runs until [`Change::apply`].
#[derive(Debug)]
pub struct Change {
    /// For the user to agree to: all that is written, run and dropped. Never log it, because an
    /// entry that is dropped can hold keys.
    pub description: String,
    step: Step,
}

#[derive(Debug)]
enum Step {
    Run(Commands),
    Edit(Edit),
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("{} could not be started: {error}", program.display())]
    NotStarted { program: PathBuf, error: io::Error },
    #[error("{} did not answer in time", .0.display())]
    TookTooLong(PathBuf),
    #[error("{} is not installed, or not in PATH", .0.display())]
    NotFound(PathBuf),
    /// What it printed.
    #[error("the agent's own command failed: {0}")]
    Refused(String),
    #[error("the agent's own command ended well, but {} does not start DataWicket", .0.display())]
    NotAdded(PathBuf),
    #[error("{} could not be read or written: {error}", path.display())]
    File { path: PathBuf, error: io::Error },
    #[error("{} is not a config file that DataWicket understands", .0.display())]
    NotUnderstood(PathBuf),
    #[error("{} has \"{name}\" twice. Remove one of them and try again", file.display())]
    Twice { file: PathBuf, name: &'static str },
    /// Holds what the user had, so never log it.
    #[error("{error}\nWhat {} said before about \"{SERVER_NAME}\" could not be put back. Check the file, and add this to it by hand:\n{entry}", file.display())]
    NotPutBack {
        error: Box<InstallError>,
        file: PathBuf,
        entry: String,
    },
    #[error("{} was changed in the meantime", .0.display())]
    Changed(PathBuf),
    #[error("{} cannot be written as text", .0.display())]
    Path(PathBuf),
}

impl Install {
    /// Fails with [`InstallError::NotFound`] when the agent program is not on this Mac. Settings
    /// that have our entry can outlast it.
    pub fn find_agent(&self) -> Result<(), InstallError> {
        match &self.agent {
            AgentProgram::Claude { program, .. } | AgentProgram::Codex { program } => {
                Program::find((program, self)).map(drop)
            }
            AgentProgram::Cursor => discovery::find_cursor(&self.home),
        }
    }

    /// What has to change. Only looks.
    pub fn plan(&self) -> Result<Plan, InstallError> {
        match &self.agent {
            AgentProgram::Claude { program, profile } => command::claude((program, profile, self)),
            AgentProgram::Codex { program } => command::codex((program, self)),
            AgentProgram::Cursor => cursor::plan(self),
        }
    }

    fn bridge(&self) -> Result<&str, InstallError> {
        let path = self.bridge.to_str();
        path.ok_or_else(|| InstallError::Path(self.bridge.clone()))
    }
}

impl Change {
    pub fn apply(self) -> Result<(), InstallError> {
        match self.step {
            Step::Run(commands) => commands.run(),
            Step::Edit(edit) => edit.write(),
        }
    }
}

/// What a config file says must not be able to change how the text around it looks.
fn as_shown(text: &str) -> String {
    escape_controls(&text.replace("\r\n", "\n")).into_owned()
}

fn file_error(path: &Path) -> impl FnOnce(io::Error) -> InstallError {
    let path = path.to_owned();
    move |error| InstallError::File { path, error }
}
