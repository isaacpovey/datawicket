// Ported from dbflux crates/dbflux_ssh/src/ssh_config.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

//! The part of `ssh_config(5)` that decides where to connect and as whom.
//! The first value found for a setting wins, as in OpenSSH.

use std::{
    io,
    path::{Path, PathBuf},
};

use glob::{MatchOptions, glob_with};

use super::{pattern::list_matches, plan::Destination};
use crate::{ConfigError, file::read_text};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_INCLUDE_DEPTH: usize = 16;
/// Room for any real path or list of jump hosts.
const MAX_VALUE_BYTES: usize = 4096;
/// As in OpenSSH.
const MAX_KNOWN_HOSTS_FILES: usize = 32;

/// `*` skips hidden files such as `.DS_Store`, as it does for OpenSSH.
const INCLUDE_MATCHING: MatchOptions = MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: true,
};

pub struct SshConfig {
    pub home: PathBuf,
    pub local_user: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSettings {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy: Option<Proxy>,
    pub host_key_alias: Option<String>,
    pub known_hosts_files: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proxy {
    None,
    Jump(Vec<Destination>),
    Command,
}

impl SshConfig {
    /// What was asked for counts as found first, so `Match user` sees it too.
    pub fn lookup(&self, wanted: &Destination) -> Result<HostSettings, ConfigError> {
        let asked_for = HostSettings {
            user: wanted.user.clone(),
            port: wanted.port,
            ..HostSettings::default()
        };
        let mut lookup = Lookup {
            config: self,
            alias: &wanted.host,
            found: asked_for.clone(),
            bytes_left: MAX_BYTES,
        };
        let path = self.home.join(".ssh/config");
        match lookup.read(
            &path,
            Scope {
                block: Block::Applies,
                depth: 0,
            },
        ) {
            Err(ConfigError::Unreadable {
                path: missing,
                source,
            }) if missing == path && source.kind() == io::ErrorKind::NotFound => Ok(asked_for),
            read => read.map(|()| lookup.found),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Applies,
    /// Depends on a condition we do not check.
    Unknown,
    Skipped,
}

/// Where a file was included from. Nothing in the file applies more surely
/// than the block around the `Include`.
#[derive(Clone, Copy)]
struct Scope {
    block: Block,
    depth: usize,
}

struct Setting<'a> {
    keyword: String,
    value: &'a str,
}

enum Fault {
    Malformed,
    Conditional,
    Include(ConfigError),
}

struct Lookup<'a> {
    config: &'a SshConfig,
    alias: &'a str,
    found: HostSettings,
    bytes_left: u64,
}

impl Lookup<'_> {
    fn read(&mut self, path: &Path, outer: Scope) -> Result<(), ConfigError> {
        let text = read_text(path, self.bytes_left).map_err(|source| ConfigError::Unreadable {
            path: path.to_owned(),
            source,
        })?;
        self.bytes_left -= u64::try_from(text.len())
            .unwrap_or(u64::MAX)
            .min(self.bytes_left);
        let mut scope = outer;
        for (index, line) in text.lines().enumerate() {
            let Some(setting) = Setting::parse(line) else {
                continue;
            };
            let applied = match setting.keyword.as_str() {
                "host" => self
                    .host_block(setting.value, outer.block)
                    .map(|block| scope.block = block),
                "match" => self
                    .match_block(setting.value, outer.block)
                    .map(|block| scope.block = block),
                "include" if scope.block != Block::Skipped => self.include(setting.value, scope),
                _ => self.set(&setting, scope.block),
            };
            applied.map_err(|fault| fault.at(path, index + 1))?;
        }
        Ok(())
    }

    fn host_block(&self, value: &str, outer: Block) -> Result<Block, Fault> {
        let patterns = words(value).ok_or(Fault::Malformed)?;
        let applies = list_matches(patterns.iter().map(String::as_str), self.alias);
        Ok(if applies { outer } else { Block::Skipped })
    }

    fn match_block(&self, value: &str, outer: Block) -> Result<Block, Fault> {
        let words = words(value).ok_or(Fault::Malformed)?;
        let mut words = words.iter().map(String::as_str);
        let mut block = outer;
        while let Some(word) = words.next() {
            let (name, attached) = match word.split_once('=') {
                Some((name, patterns)) => (name, Some(patterns)),
                None => (word, None),
            };
            let criterion = name.to_ascii_lowercase();
            let subject = match criterion.as_str() {
                "all" => continue,
                "host" => self.found.host_name.as_deref().unwrap_or(self.alias),
                "originalhost" => self.alias,
                "user" => self.user(),
                "localuser" => &self.config.local_user,
                "canonical" | "final" => {
                    block = block.and(Block::Unknown);
                    continue;
                }
                _ => {
                    attached.or_else(|| words.next());
                    block = block.and(Block::Unknown);
                    continue;
                }
            };
            let patterns = attached
                .or_else(|| words.next())
                .filter(|patterns| !patterns.is_empty())
                .ok_or(Fault::Malformed)?;
            let matches = match criterion.as_str() {
                "host" | "originalhost" => list_matches(
                    patterns.to_ascii_lowercase().split(','),
                    &subject.to_ascii_lowercase(),
                ),
                _ => list_matches(patterns.split(','), subject),
            };
            if !matches {
                block = Block::Skipped;
            }
        }
        Ok(block)
    }

    fn user(&self) -> &str {
        self.found
            .user
            .as_deref()
            .unwrap_or(&self.config.local_user)
    }

    fn include(&mut self, value: &str, scope: Scope) -> Result<(), Fault> {
        if scope.depth == MAX_INCLUDE_DEPTH {
            return Err(Fault::Malformed);
        }
        let inside = Scope {
            depth: scope.depth + 1,
            ..scope
        };
        for pattern in words(value).ok_or(Fault::Malformed)? {
            for path in self.included(&pattern)? {
                self.read(&path, inside).map_err(Fault::Include)?;
            }
        }
        Ok(())
    }

    fn included(&self, pattern: &str) -> Result<Vec<PathBuf>, Fault> {
        let home = &self.config.home;
        let pattern = home.join(".ssh").join(expand_home(pattern, home));
        let pattern = pattern.to_str().ok_or(Fault::Malformed)?;
        glob_with(pattern, INCLUDE_MATCHING)
            .or(Err(Fault::Malformed))?
            .filter(|path| !path.as_ref().is_ok_and(|path| path.is_dir()))
            .map(|path| path.map_err(unreadable))
            .collect()
    }

    fn set(&mut self, setting: &Setting, block: Block) -> Result<(), Fault> {
        let found = &mut self.found;
        let value = setting.value;
        match setting.keyword.as_str() {
            "hostname" => fill(&mut found.host_name, block, || {
                expand_tokens(&word(value)?, &[('h', self.alias)])
            }),
            "user" => fill(&mut found.user, block, || word(value)),
            "port" => fill(&mut found.port, block, || port(&word(value)?)),
            "identityfile" => fill(&mut found.identity_file, block, || word(value)),
            "hostkeyalias" => fill(&mut found.host_key_alias, block, || word(value)),
            "userknownhostsfile" => fill(&mut found.known_hosts_files, block, || {
                known_hosts_files(value)
            }),
            "proxyjump" => fill(&mut found.proxy, block, || proxy_jump(&word(value)?)),
            "proxycommand" => fill(&mut found.proxy, block, || Some(proxy_command(value))),
            _ => Ok(()),
        }
    }
}

impl Block {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Skipped, _) | (_, Self::Skipped) => Self::Skipped,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Applies, Self::Applies) => Self::Applies,
        }
    }
}

impl Fault {
    fn at(self, path: &Path, line: usize) -> ConfigError {
        let path = path.to_owned();
        match self {
            Self::Malformed => ConfigError::Malformed { path, line },
            Self::Conditional => ConfigError::Conditional { path, line },
            Self::Include(error) => error,
        }
    }
}

fn unreadable(error: glob::GlobError) -> Fault {
    Fault::Include(ConfigError::Unreadable {
        path: error.path().to_owned(),
        source: error.into(),
    })
}

fn fill<T>(
    setting: &mut Option<T>,
    block: Block,
    parse: impl FnOnce() -> Option<T>,
) -> Result<(), Fault> {
    match (&setting, block) {
        (Some(_), _) | (None, Block::Skipped) => Ok(()),
        (None, Block::Unknown) => Err(Fault::Conditional),
        (None, Block::Applies) => {
            *setting = Some(parse().ok_or(Fault::Malformed)?);
            Ok(())
        }
    }
}

impl<'a> Setting<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let line = line.trim();
        let end = line
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(line.len());
        let (keyword, rest) = line.split_at(end);
        let rest = rest.trim_start();
        let is_setting = !keyword.is_empty() && !keyword.starts_with('#');
        is_setting.then(|| Self {
            keyword: keyword.to_ascii_lowercase(),
            value: rest.strip_prefix('=').unwrap_or(rest).trim_start(),
        })
    }
}

/// `None` when a quote is left open. A `#` that starts a word starts a comment.
fn words(value: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut rest = value.trim_start();
    while !rest.is_empty() && !rest.starts_with('#') {
        let (word, after) = first_word(rest)?;
        words.push(word);
        rest = after.trim_start();
    }
    Some(words)
}

/// Quotes may start and end inside a word, as in OpenSSH. Misreading one could
/// skip a block that refuses the route.
fn first_word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut quote = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                let escaped = chars.next_if(|(_, next)| {
                    matches!(next, '\'' | '"' | '\\') || (quote.is_none() && *next == ' ')
                });
                word.push(escaped.map_or('\\', |(_, next)| next));
            }
            (None, '\'' | '"') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            (None, _) if c.is_whitespace() => return Some((word, text.split_at(at).1)),
            _ => word.push(c),
        }
    }
    quote.is_none().then_some((word, ""))
}

fn word(value: &str) -> Option<String> {
    match words(value)?.as_slice() {
        [word] if !word.is_empty() && word.len() <= MAX_VALUE_BYTES => Some(word.clone()),
        _ => None,
    }
}

fn known_hosts_files(value: &str) -> Option<Vec<String>> {
    let files = words(value)?;
    match files.as_slice() {
        [only] if only.eq_ignore_ascii_case("none") => Some(Vec::new()),
        [] => None,
        _ => Some(files).filter(|files| files.len() <= MAX_KNOWN_HOSTS_FILES),
    }
}

pub fn port(text: &str) -> Option<u16> {
    text.parse().ok().filter(|port| *port != 0)
}

fn proxy_jump(value: &str) -> Option<Proxy> {
    if value.eq_ignore_ascii_case("none") {
        return Some(Proxy::None);
    }
    let jumps: Option<Vec<Destination>> = value.split(',').map(Destination::parse).collect();
    jumps.map(Proxy::Jump)
}

fn proxy_command(value: &str) -> Proxy {
    if value.trim_end().eq_ignore_ascii_case("none") {
        Proxy::None
    } else {
        Proxy::Command
    }
}

pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(inside) => home.join(inside),
        None => PathBuf::from(path),
    }
}

/// `None` for a `%` token that is not in the list, a `${variable}`, or a result
/// that is too long.
pub fn expand_tokens(text: &str, tokens: &[(char, &str)]) -> Option<String> {
    if text.contains("${") {
        return None;
    }
    let mut pieces = text.split('%');
    let mut expanded = pieces.next()?.to_owned();
    while let Some(piece) = pieces.next() {
        let mut chars = piece.chars();
        match chars.next() {
            Some(token) => {
                let (_, value) = tokens.iter().find(|(name, _)| *name == token)?;
                expanded.push_str(value);
                expanded.push_str(chars.as_str());
            }
            // An empty piece is the gap in `%%`.
            None => {
                expanded.push('%');
                expanded.push_str(pieces.next()?);
            }
        }
        if expanded.len() > MAX_VALUE_BYTES {
            return None;
        }
    }
    Some(expanded)
}
