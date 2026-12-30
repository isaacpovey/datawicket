//! What becomes of adding DataWicket to an agent program.

use std::{path::PathBuf, sync::Arc};

use datawicket_core::text::escape_controls;
use datawicket_mcp::{AgentProgram, Change, ClaudeProfile, Install, InstallError, Plan, T3Code};
use gpui::{App, SharedString};

use super::{
    guard::Guard,
    recipes::{Program, recipe},
};
use crate::console::{sentence, with_capital};

#[derive(Clone)]
pub struct Setup {
    /// Where `datawicket-mcp` is.
    pub bridge: PathBuf,
    pub home: PathBuf,
    /// Where a program with this name is, or only its name.
    pub find: Arc<dyn Fn(&'static str) -> PathBuf + Send + Sync>,
    pub quit: Arc<dyn Fn(&App) + Send + Sync>,
}

pub struct Installer {
    pub program: Program,
    /// To do it by hand.
    pub recipe: SharedString,
    pub step: Step,
}

/// Never log one, because what the settings said before can hold keys.
pub enum Step {
    Ready,
    Looking,
    Installing,
    Connected,
    /// Just now, so a copy of the program that is running does not know yet.
    Installed,
    NotFound,
    /// Its settings could not be read, so nobody knows whether it is added.
    Unclear(SharedString),
    Failed(String),
    NotPutBack {
        words: String,
        entry: String,
    },
}

impl Step {
    /// Also when the guide is closed and opened again.
    pub fn has_to_stay(&self) -> bool {
        match self {
            Self::Looking | Self::Installing | Self::NotPutBack { .. } => true,
            Self::Ready
            | Self::Connected
            | Self::Installed
            | Self::NotFound
            | Self::Unclear(_)
            | Self::Failed(_) => false,
        }
    }

    /// Whether the person has something to read before going on.
    pub fn has_text(&self) -> bool {
        match self {
            Self::Failed(_) | Self::NotPutBack { .. } => true,
            Self::Ready
            | Self::Looking
            | Self::Installing
            | Self::Connected
            | Self::Installed
            | Self::NotFound
            | Self::Unclear(_) => false,
        }
    }
}

/// Everything that one press of a button would change.
pub struct Question {
    pub changes: Vec<(Program, Box<Change>)>,
    /// All of them, for the person to read.
    pub text: SharedString,
    pub guard: Guard,
}

pub type Planned = (Program, Result<Plan, InstallError>);

/// The agent programs on this Mac.
pub struct Found {
    pub installers: Vec<Installer>,
    /// Or why its settings could not be read.
    pub t3_code: Result<T3Code, SharedString>,
}

impl Found {
    /// macOS cannot tell them apart, so they share what the person allows.
    pub fn has_several_profiles(&self) -> bool {
        let mut programs = self.installers.iter().map(|it| &it.program);
        programs.any(Program::is_other_profile)
    }
}

impl Question {
    pub fn new((changes, guard): (Vec<(Program, Box<Change>)>, Guard)) -> Self {
        let all = changes.iter();
        let all = all.map(|(program, it)| format!("{}\n{}", program.label(), it.description));
        let text = all.collect::<Vec<_>>().join("\n\n").into();
        Self {
            changes,
            text,
            guard,
        }
    }
}

fn in_words(error: &InstallError) -> String {
    // It can hold what another program printed.
    escape_controls(&error.to_string()).into_owned()
}

impl From<InstallError> for Step {
    fn from(error: InstallError) -> Self {
        let words = in_words(&error);
        match error {
            InstallError::NotFound(_) => Self::NotFound,
            InstallError::NotPutBack { entry, .. } => Self::NotPutBack {
                // Whole, however long it is.
                words: with_capital(&words),
                entry,
            },
            InstallError::NotStarted { .. }
            | InstallError::TookTooLong(_)
            | InstallError::Refused(_)
            | InstallError::NotAdded(_)
            | InstallError::File { .. }
            | InstallError::NotUnderstood(_)
            | InstallError::Twice { .. }
            | InstallError::Changed(_)
            | InstallError::Path(_) => Self::Failed(sentence(&words)),
        }
    }
}

impl Setup {
    pub fn install(&self, program: &Program) -> Install {
        Install {
            agent: match program {
                Program::Claude(profile) => AgentProgram::Claude {
                    program: (self.find)("claude"),
                    profile: profile.clone(),
                },
                Program::Codex => AgentProgram::Codex {
                    program: (self.find)("codex"),
                },
                Program::Cursor => AgentProgram::Cursor,
            },
            bridge: self.bridge.clone(),
            home: self.home.clone(),
        }
    }

    /// Blocks while it looks at files. `None` without `datawicket-mcp`.
    pub fn plans(&self, programs: Vec<Program>) -> Option<Vec<Planned>> {
        if !self.bridge.is_file() {
            return None;
        }
        let plans = programs.into_iter().map(|program| {
            let plan = self.install(&program).plan();
            (program, plan)
        });
        Some(plans.collect())
    }

    /// Blocks while it looks at files. `None` without `datawicket-mcp`.
    pub fn discover(&self) -> Result<Option<Found>, InstallError> {
        if !self.bridge.is_file() {
            return Ok(None);
        }
        let profiles = ClaudeProfile::all(&self.home)?;
        let programs = profiles
            .into_iter()
            .map(Program::Claude)
            .chain([Program::Codex, Program::Cursor]);
        let found = programs.map(|program| {
            let recipe = recipe((&program, &self.bridge));
            Ok(Installer {
                step: self.first_step(&program),
                recipe: recipe.ok_or_else(|| InstallError::Path(self.bridge.clone()))?,
                program,
            })
        });
        let mut installers: Vec<_> = found.collect::<Result<_, InstallError>>()?;
        // Without the program its other profiles say nothing more.
        installers
            .retain(|it| !it.program.is_other_profile() || !matches!(it.step, Step::NotFound));
        let t3_code = T3Code::look((&self.home, &self.bridge));
        Ok(Some(Found {
            installers,
            t3_code: t3_code.map_err(|error| sentence(&in_words(&error)).into()),
        }))
    }

    fn first_step(&self, program: &Program) -> Step {
        let install = self.install(program);
        match install.find_agent().and_then(|()| install.plan()) {
            Ok(Plan::AlreadyInstalled) => Step::Connected,
            Ok(Plan::Change(_)) => Step::Ready,
            Err(InstallError::NotFound(_)) => Step::NotFound,
            Err(error) => Step::Unclear(sentence(&in_words(&error)).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_entry_can_be_copied_whole_however_long_it_is() {
        let entry = format!(r#"{{"command":"{}"}}"#, "long".repeat(1_000));
        let lost = InstallError::NotPutBack {
            error: Box::new(InstallError::TookTooLong("claude".into())),
            file: PathBuf::from("/settings"),
            entry: entry.clone(),
        };
        let Step::NotPutBack { entry: copied, .. } = lost.into() else {
            panic!("the old entry is gone");
        };
        assert_eq!(copied, entry);
    }
}
