//! Finds our entry in the config files of agent programs.

use std::{fs, io, path::Path};

use jsonc_parser::{
    ParseOptions,
    cst::{CstNode, CstObject, CstObjectProp, CstRootNode},
    parse_to_value,
};

use crate::{InstallError, SERVER_NAME, file_error};

pub(crate) const SERVERS: &str = "mcpServers";

#[derive(Debug)]
pub(crate) enum ConfigError {
    /// Not in the format of the file, or something else where an object should be.
    NotUnderstood,
    /// Which of the two an agent program reads is up to it.
    Twice(&'static str),
}

/// What a file says about us, as it is written there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Our command and nothing else.
    Ours,
    Other(String),
}

/// Looks for an entry that starts this program.
pub(crate) type LookUp = fn((&str, &str)) -> Result<Option<Entry>, ConfigError>;

impl ConfigError {
    pub(crate) fn in_file(self, file: &Path) -> InstallError {
        let file = file.to_owned();
        match self {
            Self::NotUnderstood => InstallError::NotUnderstood(file),
            Self::Twice(name) => InstallError::Twice { file, name },
        }
    }
}

/// `None` when there is no file.
pub(crate) fn read_file(file: &Path) -> Result<Option<String>, InstallError> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        read => read.map(Some).map_err(file_error(file)),
    }
}

/// JSON, also with comments, whose top level is an object or nothing at all.
pub(crate) fn read(config: &str) -> Result<CstRootNode, ConfigError> {
    let root = CstRootNode::parse(config, &ParseOptions::default());
    root.or(Err(ConfigError::NotUnderstood))
}

/// `None` when there is nothing there.
pub(crate) fn member(
    (object, name): (&CstObject, &'static str),
) -> Result<Option<CstObjectProp>, ConfigError> {
    let named = object.properties().into_iter();
    let mut named = named.filter(|member| member.decoded_name().as_deref() == Some(name));
    match (named.next(), named.next()) {
        (_, Some(_)) => Err(ConfigError::Twice(name)),
        (found, None) => Ok(found),
    }
}

/// In a JSON file, such as those of Claude Code and Cursor.
pub(crate) fn json_entry((config, bridge): (&str, &str)) -> Result<Option<Entry>, ConfigError> {
    let Some(config) = read(config)?.value() else {
        return Ok(None);
    };
    let config = config.as_object().ok_or(ConfigError::NotUnderstood)?;
    let Some(servers) = member((&config, SERVERS))? else {
        return Ok(None);
    };
    let servers = servers.object_value().ok_or(ConfigError::NotUnderstood)?;
    entry_among((&servers, bridge))
}

pub(crate) fn entry_among(
    (servers, bridge): (&CstObject, &str),
) -> Result<Option<Entry>, ConfigError> {
    let Some(entry) = member((servers, SERVER_NAME))? else {
        return Ok(None);
    };
    let entry = entry.object_value().ok_or(ConfigError::NotUnderstood)?;
    Ok(Some(match is_only((&entry, bridge)) {
        true => Entry::Ours,
        false => Entry::Other(entry.to_string()),
    }))
}

/// An agent program can write the same entry with other spaces.
pub(crate) fn means_the_same((one, other): (&str, &str)) -> bool {
    let value = |entry| parse_to_value(entry, &ParseOptions::default()).ok();
    value(one).is_some_and(|one| Some(one) == value(other))
}

/// Whether it gives its server something that can be a secret.
pub(crate) fn can_hold_keys(entry: &str) -> bool {
    let entry = read(entry).ok().and_then(|entry| entry.object_value());
    entry.is_none_or(|entry| {
        entry.properties().iter().any(|member| {
            let name = member.decoded_name();
            let is_empty = member
                .object_value()
                .is_some_and(|it| it.properties().is_empty());
            matches!(name.as_deref(), Some("env" | "headers")) && !is_empty
        })
    })
}

/// Claude Code writes down more than it is told to, without a meaning.
fn is_only((entry, bridge): (&CstObject, &str)) -> bool {
    let has_no_meaning = |member: &CstObjectProp| {
        let Some(value) = member.value() else {
            return false;
        };
        match member.decoded_name().as_deref() {
            Some("command") => is_text((&value, bridge)),
            Some("type") => is_text((&value, "stdio")),
            Some("args") => value.as_array().is_some_and(|it| it.elements().is_empty()),
            Some("env") => value
                .as_object()
                .is_some_and(|it| it.properties().is_empty()),
            Some(_) | None => false,
        }
    };
    let members = entry.properties();
    members.iter().all(has_no_meaning)
        && members
            .iter()
            .any(|member| member.decoded_name().as_deref() == Some("command"))
}

fn is_text((value, expected): (&CstNode, &str)) -> bool {
    let text = value.as_string_lit();
    text.is_some_and(|text| text.decoded_value().is_ok_and(|text| text == expected))
}

/// In the TOML file of Codex.
pub(crate) fn toml_entry((config, bridge): (&str, &str)) -> Result<Option<Entry>, ConfigError> {
    const SERVERS: &str = "mcp_servers";
    let config: toml::Table = config.parse().or(Err(ConfigError::NotUnderstood))?;
    let Some(servers) = config.get(SERVERS) else {
        return Ok(None);
    };
    let servers = servers.as_table().ok_or(ConfigError::NotUnderstood)?;
    let Some(entry) = servers.get(SERVER_NAME) else {
        return Ok(None);
    };
    let ours = toml::Table::from_iter([("command".to_owned(), bridge.into())]);
    if entry.as_table() == Some(&ours) {
        return Ok(Some(Entry::Ours));
    }
    let only_this = toml::Table::from_iter([(SERVER_NAME.to_owned(), entry.clone())]);
    let whole = toml::Table::from_iter([(SERVERS.to_owned(), only_this.into())]);
    Ok(Some(Entry::Other(whole.to_string())))
}
