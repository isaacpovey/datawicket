//! How to make an agent program start `datawicket-mcp`.

use std::path::Path;

use gpui::SharedString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Claude,
    Codex,
    Cursor,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
        }
    }
}

/// What to do in one agent, by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub program: Program,
    pub hint: &'static str,
    pub text: SharedString,
}

/// `None` for a path that is not text, which no command could hold.
pub fn recipes(bridge: &Path) -> Option<[Recipe; 3]> {
    let path = bridge.to_str()?;
    let quoted = shlex::try_quote(path).ok()?;
    let entry = serde_json::json!({ "mcpServers": { "datawicket": { "command": path } } });
    Some([
        Recipe {
            program: Program::Claude,
            hint: "Run this in a terminal.",
            text: format!("claude mcp add --scope user datawicket -- {quoted}").into(),
        },
        Recipe {
            program: Program::Codex,
            hint: "Run this in a terminal.",
            text: format!("codex mcp add datawicket -- {quoted}").into(),
        },
        Recipe {
            program: Program::Cursor,
            hint: "Add this to ~/.cursor/mcp.json.",
            text: format!("{entry:#}").into(),
        },
    ])
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn commands_hold_any_path() {
        let app = Path::new("/Applications/Data Wicket's.app/Contents/MacOS/datawicket-mcp");
        let [claude, codex, cursor] = recipes(app).unwrap();
        for (recipe, start) in [
            (
                claude,
                [
                    "claude",
                    "mcp",
                    "add",
                    "--scope",
                    "user",
                    "datawicket",
                    "--",
                ]
                .as_slice(),
            ),
            (codex, &["codex", "mcp", "add", "datawicket", "--"]),
        ] {
            let words = shlex::split(&recipe.text).unwrap();
            let (path, before) = words.split_last().unwrap();
            assert_eq!(before, start);
            assert_eq!(Path::new(path), app);
        }
        let entry: serde_json::Value = serde_json::from_str(&cursor.text).unwrap();
        let command = &entry["mcpServers"]["datawicket"]["command"];
        assert_eq!(command.as_str(), app.to_str());
    }
}
