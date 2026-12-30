//! Claude Code and Codex, which change their own files.

use std::path::{Path, PathBuf};

use crate::{
    Change, ClaudeProfile, Install, InstallError, Plan, SERVER_NAME, Step, as_shown,
    config::{Entry, LookUp, is_another_copy, json_entry, means_the_same, read_file, toml_entry},
    program::Program,
};

const IN_CLAUDE: [&str; 3] = ["--scope", "user", SERVER_NAME];

/// One call of an agent program.
type Arguments = Vec<String>;

#[derive(Debug)]
pub(crate) struct Commands {
    program: Program,
    /// Run in this order, until one fails.
    all: Vec<Arguments>,
    /// Puts back the old entry, where the program can do that.
    put_back: Option<Arguments>,
    watched: Watched,
    before: Option<Entry>,
}

/// The entry that a program changes. Read from its file, because `claude mcp get` starts every
/// server that it is asked about, and so the app.
#[derive(Debug)]
struct Watched {
    file: PathBuf,
    look_up: LookUp,
    bridge: String,
}

pub(crate) fn claude(
    (path, profile, install): (&Path, &ClaudeProfile, &Install),
) -> Result<Plan, InstallError> {
    let bridge = install.bridge()?;
    let watched = Watched {
        file: profile.file(&install.home),
        look_up: json_entry,
        bridge: bridge.to_owned(),
    };
    let add = arguments(&[&["mcp", "add"], &IN_CLAUDE, &["--", bridge]]);
    let before = watched.entry()?;
    let (all, put_back) = match &before {
        Some(Entry::Ours) => return Ok(Plan::AlreadyInstalled),
        None => (vec![add], None),
        Some(Entry::Other(old)) => {
            // `add` does not replace one.
            let remove = arguments(&[&["mcp", "remove"], &IN_CLAUDE]);
            // Every program on this Mac can see what others are started with.
            let put_back = is_another_copy(old)
                .then(|| arguments(&[&["mcp", "add-json"], &IN_CLAUDE, &[old]]));
            (vec![remove, add], put_back)
        }
    };
    let program = Program::find((path, install))?;
    change(Commands {
        program: match profile {
            ClaudeProfile::Usual => program,
            ClaudeProfile::Folder(folder) => program.with(("CLAUDE_CONFIG_DIR", folder)),
        },
        all,
        put_back,
        watched,
        before,
    })
}

pub(crate) fn codex((path, install): (&Path, &Install)) -> Result<Plan, InstallError> {
    let bridge = install.bridge()?;
    let watched = Watched {
        file: install.home.join(".codex/config.toml"),
        look_up: toml_entry,
        bridge: bridge.to_owned(),
    };
    let before = watched.entry()?;
    if before == Some(Entry::Ours) {
        return Ok(Plan::AlreadyInstalled);
    }
    change(Commands {
        program: Program::find((path, install))?,
        // This replaces one, all of it.
        all: vec![arguments(&[&["mcp", "add", SERVER_NAME, "--", bridge]])],
        put_back: None,
        watched,
        before,
    })
}

fn arguments(parts: &[&[&str]]) -> Arguments {
    parts.concat().into_iter().map(str::to_owned).collect()
}

fn change(commands: Commands) -> Result<Plan, InstallError> {
    let typed = |arguments: &Arguments| commands.program.typed(arguments);
    let all: Vec<_> = commands.all.iter().map(typed).collect::<Result<_, _>>()?;
    let file = commands.watched.file.display();
    let mut description = vec![
        format!("Run this:\n{}", all.join("\n")),
        match &commands.before {
            Some(Entry::Other(old)) => format!(
                "It replaces everything that {file} says about \"{SERVER_NAME}\" now:\n{old}"
            ),
            Some(Entry::Ours) | None => format!("It adds \"{SERVER_NAME}\" to {file}."),
        },
    ];
    if let Some(put_back) = &commands.put_back {
        let put_back = typed(put_back)?;
        description.push(format!("If it fails, this puts that back:\n{put_back}"));
    }
    Ok(Plan::Change(Box::new(Change {
        description: as_shown(&description.join("\n\n")),
        step: Step::Run(commands),
    })))
}

impl Commands {
    pub(crate) fn run(self) -> Result<(), InstallError> {
        if self.watched.entry()? != self.before {
            return Err(InstallError::Changed(self.watched.file));
        }
        let ran = self.all.iter().try_for_each(|one| self.program.run(one));
        ran.and_then(|()| self.watched.has_ours())
            .map_err(|error| self.after_failing(error))
    }

    /// The old entry is there again after this, or the error has it.
    fn after_failing(self, error: InstallError) -> InstallError {
        let Some(Entry::Other(old)) = &self.before else {
            return error;
        };
        let now = self.watched.entry().ok();
        if now.as_ref() == Some(&self.before) {
            return error;
        }
        let was_put_back = match (now, &self.put_back) {
            (Some(None), Some(put_back)) => self.program.run(put_back).is_ok(),
            _ => false,
        };
        match self.watched.entry() {
            Ok(Some(Entry::Other(now))) if was_put_back && means_the_same((&now, old)) => error,
            _ => InstallError::NotPutBack {
                error: Box::new(error),
                file: self.watched.file,
                entry: as_shown(old),
            },
        }
    }
}

impl Watched {
    /// A program can end well and still have written to another file, or nothing.
    fn has_ours(&self) -> Result<(), InstallError> {
        match self.entry()? {
            Some(Entry::Ours) => Ok(()),
            Some(Entry::Other(_)) | None => Err(InstallError::NotAdded(self.file.clone())),
        }
    }

    fn entry(&self) -> Result<Option<Entry>, InstallError> {
        let config = read_file(&self.file)?.unwrap_or_default();
        let entry = (self.look_up)((&config, &self.bridge));
        entry.map_err(|error| error.in_file(&self.file))
    }
}
