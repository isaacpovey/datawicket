//! How each agent program is connected by hand.

use std::path::Path;

use datawicket_mcp::ClaudeProfile;
use datawicket_ui::Logo;
use gpui::SharedString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    Claude(ClaudeProfile),
    Codex,
    Cursor,
}

impl Program {
    pub fn name(&self) -> &'static str {
        self.logo().word()
    }

    pub fn logo(&self) -> Logo {
        match self {
            Self::Claude(_) => Logo::ClaudeCode,
            Self::Codex => Logo::Codex,
            Self::Cursor => Logo::Cursor,
        }
    }

    pub fn is_other_profile(&self) -> bool {
        matches!(self, Self::Claude(ClaudeProfile::Folder(_)))
    }

    /// The folder that tells one profile of a program from another.
    pub fn folder(&self) -> Option<SharedString> {
        match self {
            Self::Claude(ClaudeProfile::Folder(folder)) => {
                let name = folder.file_name().unwrap_or(folder.as_os_str());
                Some(format!("~/{}", name.to_string_lossy()).into())
            }
            Self::Claude(ClaudeProfile::Usual) | Self::Codex | Self::Cursor => None,
        }
    }

    /// Tells it from every other one.
    pub fn label(&self) -> String {
        match self.folder() {
            Some(folder) => format!("{} in {folder}", self.name()),
            None => self.name().to_owned(),
        }
    }
}

/// What to run in a terminal, or for Cursor what to add to `~/.cursor/mcp.json`.
pub fn recipe((program, bridge): (&Program, &Path)) -> Option<SharedString> {
    let path = bridge.to_str()?;
    let command = |words: &[&str]| shlex::try_join(words.iter().copied()).ok();
    let claude = [
        "claude",
        "mcp",
        "add",
        "--scope",
        "user",
        "datawicket",
        "--",
        path,
    ];
    let text = match program {
        Program::Claude(ClaudeProfile::Usual) => command(&claude)?,
        Program::Claude(ClaudeProfile::Folder(folder)) => {
            let folder = format!("CLAUDE_CONFIG_DIR={}", folder.to_str()?);
            command(&[&["env", &folder], claude.as_slice()].concat())?
        }
        Program::Codex => command(&["codex", "mcp", "add", "datawicket", "--", path])?,
        Program::Cursor => {
            let entry = serde_json::json!({ "mcpServers": { "datawicket": { "command": path } } });
            format!("{entry:#}")
        }
    };
    Some(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_hold_any_path() {
        let app = "/Applications/Data Wicket's.app/Contents/MacOS/datawicket-mcp";
        let text = |program| recipe((&program, Path::new(app))).unwrap();
        let claude = "claude mcp add --scope user datawicket --";
        let folder = ClaudeProfile::Folder("/Users/me/.claude-my work".into());
        for (program, before) in [
            (Program::Claude(ClaudeProfile::Usual), claude.to_owned()),
            (
                Program::Claude(folder),
                format!("env 'CLAUDE_CONFIG_DIR=/Users/me/.claude-my work' {claude}"),
            ),
            (Program::Codex, "codex mcp add datawicket --".to_owned()),
        ] {
            let mut expected = shlex::split(&before).unwrap();
            expected.push(app.to_owned());
            assert_eq!(shlex::split(&text(program)).unwrap(), expected);
        }
        let entry: serde_json::Value = serde_json::from_str(&text(Program::Cursor)).unwrap();
        let command = &entry["mcpServers"]["datawicket"]["command"];
        assert_eq!(command.as_str(), Some(app));
    }
}
