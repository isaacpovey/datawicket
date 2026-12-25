//! What becomes of adding DataWicket to an agent program.

use std::{mem, path::PathBuf, sync::Arc, time::Instant};

use datawicket_core::text::escape_controls;
use datawicket_mcp::{AgentProgram, Change, Install, InstallError};
use gpui::{App, Pixels, ScrollHandle, point, px};

use super::{
    guard::Guard,
    recipes::{Program, Recipe},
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
    pub recipe: Recipe,
    pub step: Step,
    /// How far the person has read what the step says.
    pub read: ScrollHandle,
}

impl Installer {
    pub fn read_on(&self, by: Pixels) {
        let end = -self.read.max_offset().y;
        let to = (self.read.offset().y - by).clamp(end, px(0.));
        self.read.set_offset(point(px(0.), to));
    }
}

/// Never log one, because what the settings said before can hold keys.
pub enum Step {
    Ready,
    Looking,
    Asks { change: Change, guard: Guard },
    Installing,
    AlreadyInstalled,
    Installed,
    NotFound,
    Failed(String),
    NotPutBack { words: String, entry: String },
}

impl Step {
    /// Also when the guide is closed and opened again.
    pub fn has_to_stay(&self) -> bool {
        match self {
            Self::Looking | Self::Installing | Self::NotPutBack { .. } => true,
            Self::Ready
            | Self::Asks { .. }
            | Self::AlreadyInstalled
            | Self::Installed
            | Self::NotFound
            | Self::Failed(_) => false,
        }
    }

    /// Whether the person has something to read and decide.
    pub fn is_question(&self) -> bool {
        match self {
            Self::Asks { .. } | Self::Failed(_) | Self::NotPutBack { .. } => true,
            Self::Ready
            | Self::Looking
            | Self::Installing
            | Self::AlreadyInstalled
            | Self::Installed
            | Self::NotFound => false,
        }
    }

    /// The change that the person saw, once they had the time to look at it.
    pub fn agree(&mut self, now: Instant) -> Option<Change> {
        let Self::Asks { guard, .. } = self else {
            return None;
        };
        if !guard.lets_through(now) {
            return None;
        }
        let Self::Asks { change, .. } = mem::replace(self, Self::Installing) else {
            return None;
        };
        Some(change)
    }
}

impl From<InstallError> for Step {
    fn from(error: InstallError) -> Self {
        // It can hold what another program printed.
        let words = escape_controls(&error.to_string()).into_owned();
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
            | InstallError::File { .. }
            | InstallError::NotUnderstood(_)
            | InstallError::Twice { .. }
            | InstallError::Changed(_)
            | InstallError::Path(_) => Self::Failed(sentence(&words)),
        }
    }
}

impl Setup {
    pub fn install(&self, program: Program) -> Install {
        Install {
            agent: match program {
                Program::Claude => AgentProgram::Claude {
                    program: (self.find)("claude"),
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
