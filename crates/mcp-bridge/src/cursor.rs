use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use jsonc_parser::cst::CstInputValue;
use tempfile::NamedTempFile;

use crate::{
    Change, Install, InstallError, Plan, SERVER_NAME, Step, as_shown,
    config::{ConfigError, Entry, SERVERS, entry_among, member, read, read_file},
    file_error,
};

/// A new text for a file, for as long as the file still says what it was made from.
#[derive(Debug)]
pub(crate) struct Edit {
    /// Not a link to it.
    file: PathBuf,
    /// `None` when there is no file yet.
    before: Option<String>,
    after: String,
}

/// A config with nothing but our entry added or replaced.
struct Edited {
    config: String,
    /// The new entry with its name, as it stands in there.
    new: String,
    old: Option<String>,
}

pub(crate) fn plan(install: &Install) -> Result<Plan, InstallError> {
    let bridge = install.bridge()?;
    let file = behind_links(&install.home.join(".cursor/mcp.json"))?;
    let before = read_file(&file)?;
    let config = before.as_deref().unwrap_or_default();
    let edited = with_server((config, bridge)).map_err(|error| error.in_file(&file))?;
    let Some(Edited { config, new, old }) = edited else {
        return Ok(Plan::AlreadyInstalled);
    };
    let shown = format!(
        "Change {} so that \"{SERVERS}\" has this:\n{new}",
        file.display()
    );
    Ok(Plan::Change(Box::new(Change {
        description: as_shown(&match old {
            Some(old) => format!("{shown}\n\nIt replaces all of this:\n{old}"),
            None => shown,
        }),
        step: Step::Edit(Edit {
            file,
            before,
            after: config,
        }),
    })))
}

/// `None` when our entry is there already.
fn with_server((config, bridge): (&str, &str)) -> Result<Option<Edited>, ConfigError> {
    let root = read(config)?;
    let config = root
        .object_value_or_create()
        .ok_or(ConfigError::NotUnderstood)?;
    // Asked first, because the next line takes the first of two.
    member((&config, SERVERS))?;
    let servers = config.object_value_or_create(SERVERS);
    let servers = servers.ok_or(ConfigError::NotUnderstood)?;
    let old = match entry_among((&servers, bridge))? {
        Some(Entry::Ours) => return Ok(None),
        Some(Entry::Other(old)) => Some(old),
        None => None,
    };
    let command = ("command".to_owned(), CstInputValue::from(bridge));
    let entry = CstInputValue::Object(vec![command]);
    let new = match member((&servers, SERVER_NAME))? {
        Some(member) => {
            member.set_value(entry);
            member
        }
        None => servers.append(SERVER_NAME, entry),
    };
    Ok(Some(Edited {
        config: root.to_string(),
        new: new.to_string(),
        old,
    }))
}

/// People keep config files elsewhere and link to them. Replacing the link would cut that.
fn behind_links(file: &Path) -> Result<PathBuf, InstallError> {
    let is_missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    match file.symlink_metadata() {
        Err(error) if is_missing(&error) => {}
        Ok(_) | Err(_) => return file.canonicalize().map_err(file_error(file)),
    }
    let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else {
        return Ok(file.to_owned());
    };
    match folder.canonicalize() {
        Err(error) if is_missing(&error) => Ok(file.to_owned()),
        folder => Ok(folder.map_err(file_error(file))?.join(name)),
    }
}

impl Edit {
    /// In one step, so that a crash leaves the old file or the new one.
    pub(crate) fn write(self) -> Result<(), InstallError> {
        let Self {
            file,
            before,
            after,
        } = self;
        if read_file(&file)? != before {
            return Err(InstallError::Changed(file));
        }
        replace((&file, &after)).map_err(file_error(&file))
    }
}

fn replace((file, text): (&Path, &str)) -> io::Result<()> {
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let mut new = NamedTempFile::new_in(folder)?;
    new.write_all(text.as_bytes())?;
    match file.metadata() {
        Ok(old) => new.as_file().set_permissions(old.permissions())?,
        // A new one stays readable for the user alone.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    new.as_file().sync_all()?;
    new.persist(file)?;
    Ok(())
}
