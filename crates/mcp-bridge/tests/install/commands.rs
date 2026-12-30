//! Programs that stand in for Claude Code and Codex.

use std::{fs, path::PathBuf};

use datawicket_mcp::{AgentProgram, ClaudeProfile, InstallError, Plan};

use super::home::{BRIDGE, Home};

const CLAUDE: &str = ".claude.json";

fn usual_claude(program: PathBuf) -> AgentProgram {
    AgentProgram::Claude {
        program,
        profile: ClaudeProfile::Usual,
    }
}

fn claudes(entry: &str) -> String {
    format!(r#"{{ "mcpServers": {{ "other": {{}}, "datawicket": {entry} }} }}"#)
}

/// What Claude Code itself writes.
fn as_claude_writes(path: &str) -> String {
    claudes(&format!(
        r#"{{ "type": "stdio", "command": "{path}", "args": [], "env": {{}} }}"#
    ))
}

/// What each of them does to add an entry.
pub const CLAUDE_WRITES: &str = r#"[ "$2" != add ] || printf '{"mcpServers":{"datawicket":{"type":"stdio","command":"%s","args":[],"env":{}}}}' "$7" > "${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json""#;
const CODEX_WRITES: &str = r#"mkdir -p "$HOME/.codex"; printf '[mcp_servers.datawicket]\ncommand = "%s"\n' "$5" > "$HOME/.codex/config.toml""#;

const ADDS: &str = "mcp add --scope user datawicket --";
const REMOVES: &str = "mcp remove --scope user datawicket";

#[test]
fn claude_adds_it_itself() {
    let add = format!("{ADDS} {BRIDGE}\n");
    let replace = format!("{REMOVES}\n{add}");
    let with_more = format!(r#"{{ "command": "{BRIDGE}", "env": {{ "A": "1" }} }}"#);
    for (config, expected) in [
        (None, &add),
        (Some(r#"{ "projects": {} }"#.to_owned()), &add),
        (Some(as_claude_writes("/old")), &replace),
        (Some(claudes(&with_more)), &replace),
        (
            Some(claudes(r#"{ "url": "https://example.com" }"#)),
            &replace,
        ),
    ] {
        let home = Home::new();
        if let Some(config) = &config {
            home.write((CLAUDE, config));
        }
        let program = home.program(CLAUDE_WRITES);
        let claude = usual_claude(program);
        // Looking does not run anything.
        home.plan(claude.clone()).unwrap();
        assert!(!home.path("calls").exists());
        home.installs(claude).unwrap();
        assert_eq!(home.read("calls"), *expected);
    }
    let home = Home::new();
    home.write((CLAUDE, &as_claude_writes(BRIDGE)));
    let program = home.path("missing");
    assert!(home.has_nothing_to_do(usual_claude(program)));
}

#[test]
fn another_profile_gets_the_entry_in_its_own_folder() {
    let home = Home::new();
    home.write((CLAUDE, &as_claude_writes(BRIDGE)));
    let file = ".claude-my work/.claude.json";
    home.write((file, "{}"));
    let folder = home.path(".claude-my work");
    let program = home.program(&format!(
        r#"echo "$CLAUDE_CONFIG_DIR" >> "$HOME/calls"; {CLAUDE_WRITES}"#
    ));
    let claude = AgentProgram::Claude {
        program,
        profile: ClaudeProfile::Folder(folder.clone()),
    };
    let folder = folder.to_str().unwrap();
    let shown = home.shown(claude.clone());
    let typed = shlex::split(shown.lines().nth(1).unwrap()).unwrap();
    assert_eq!(typed[..2], ["env", &format!("CLAUDE_CONFIG_DIR={folder}")]);

    home.installs(claude.clone()).unwrap();
    assert_eq!(home.read("calls"), format!("{ADDS} {BRIDGE}\n{folder}\n"));
    assert!(home.has_nothing_to_do(claude));
}

#[test]
fn a_program_that_adds_nothing_did_not_install() {
    let home = Home::new();
    let program = home.program("");
    for agent in [
        usual_claude(program.clone()),
        AgentProgram::Codex { program },
    ] {
        let refused = home.installs(agent);
        assert!(matches!(refused, Err(InstallError::NotAdded(_))));
    }
}

/// Starts another copy of the program.
fn old_entry(home: &Home) -> String {
    let copy = "it's/old/datawicket-mcp";
    home.write((copy, ""));
    let command = home.path(copy);
    format!(
        r#"{{ "command": "{}", "args": [], "env": {{}} }}"#,
        command.display()
    )
}

/// Removes and puts back like Claude Code, which writes it with other spaces. What it does to add
/// one comes on top.
fn fake_claude((home, add): (&Home, &str)) -> AgentProgram {
    let file = r#""$HOME/.claude.json""#;
    let script = format!(
        r#"case $2 in
        remove) echo '{{}}' > {file} ;;
        add) {add} ;;
        add-json) printf '{{"mcpServers":{{"%s":%s}}}}' "$5" "$(echo "$6" | tr -d ' ')" > {file} ;;
        esac"#
    );
    let program = home.program(&script);
    usual_claude(program)
}

#[test]
fn claudes_old_entry_is_shown_and_comes_back_when_adding_fails() {
    let home = Home::new();
    let old = old_entry(&home);
    home.write((CLAUDE, &claudes(&old)));
    let claude = fake_claude((&home, "exit 1"));
    let shown = home.shown(claude.clone());
    let absolute = home.path("agent");
    assert!(shown.contains(absolute.to_str().unwrap()));
    assert!(shown.contains(&old));
    let refused = home.installs(claude);
    assert!(matches!(refused, Err(InstallError::Refused(_))));
    let entry = old.replace(' ', "");
    let expected = format!(r#"{{"mcpServers":{{"datawicket":{entry}}}}}"#);
    assert_eq!(home.read(CLAUDE), expected);
}

#[test]
fn an_entry_that_cannot_be_put_back_is_given_to_the_user() {
    for adds in [
        // Everything fails from then on.
        r#"echo exit 1 > "$HOME/agent"; exit 1"#,
        // It fails after something else is there.
        r#"echo '{ "mcpServers": { "datawicket": {} } }' > "$HOME/.claude.json"; exit 1"#,
        // Something else is there after it was put back.
        r#"printf '#!/bin/sh\necho %s > "$HOME/.claude.json"' "'{ \"mcpServers\": { \"datawicket\": {} } }'" > "$HOME/agent"; exit 1"#,
    ] {
        let home = Home::new();
        let old = old_entry(&home);
        home.write((CLAUDE, &claudes(&old)));
        let refused = home.installs(fake_claude((&home, adds)));
        let Err(InstallError::NotPutBack { file, entry, .. }) = refused else {
            panic!("{refused:?}")
        };
        assert_eq!(file, home.path(CLAUDE));
        assert_eq!(entry, old);
    }
}

/// Everybody on the Mac can see what a program was started with.
#[test]
fn an_old_entry_with_keys_is_not_handed_to_a_program() {
    for old in [
        r#"{ "command": "/old", "env": { "KEY": "secret" } }"#,
        r#"{ "url": "https://example.com", "headers": { "Authorization": "secret" } }"#,
        r#"{ "url": "https://example.com?key=secret" }"#,
        r#"{ "command": "/old/datawicket-mcp", "args": ["--key", "secret"] }"#,
        r#"{ "command": "/old --key=secret" }"#,
        r#"{ "command": "env KEY=secret /old/datawicket-mcp" }"#,
        r#"{ "command": "HOME/copy/datawicket-mcp" /* secret */ }"#,
    ] {
        let home = Home::new();
        home.write(("copy/datawicket-mcp", ""));
        let old = &old.replace(
            "HOME",
            home.path("").to_str().unwrap().trim_end_matches('/'),
        );
        home.write((CLAUDE, &claudes(old)));
        let claude = fake_claude((&home, "exit 1"));
        assert!(!home.shown(claude.clone()).contains("add-json"));
        let refused = home.installs(claude);
        let Err(InstallError::NotPutBack { entry, .. }) = refused else {
            panic!("{refused:?}")
        };
        assert_eq!(entry, *old);
        assert!(!home.read("calls").contains("secret"));
    }
}

#[test]
fn nothing_runs_when_the_entry_is_not_the_one_that_was_shown() {
    let home = Home::new();
    home.write((CLAUDE, &as_claude_writes("/old")));
    let claude = fake_claude((&home, ""));
    let Plan::Change(change) = home.plan(claude).unwrap() else {
        panic!("nothing to do")
    };
    home.write((CLAUDE, &as_claude_writes("/other")));
    assert!(matches!(change.apply(), Err(InstallError::Changed(_))));
    assert!(!home.path("calls").exists());
}

const CODEX: &str = ".codex/config.toml";

#[test]
fn codex_adds_it_itself() {
    let entry = |more: &str| format!("# mine\n[mcp_servers.datawicket]\n{more}\n");
    let ours = format!("command = \"{BRIDGE}\"");
    let with_more = format!("{ours}\nenabled = false\n[mcp_servers.datawicket.env]\nA = \"1\"");
    for (config, dropped) in [
        (None, vec![]),
        (Some("model = \"x\"".to_owned()), vec![]),
        (Some(entry("command = \"/old\"")), vec!["\"/old\""]),
        (
            Some(entry(&with_more)),
            vec!["enabled = false", "A = \"1\""],
        ),
    ] {
        let home = Home::new();
        if let Some(config) = &config {
            home.write((CODEX, config));
        }
        let program = home.program(CODEX_WRITES);
        let codex = AgentProgram::Codex { program };
        let shown = home.shown(codex.clone());
        assert!(
            dropped.iter().all(|dropped| shown.contains(dropped)),
            "{shown}"
        );
        assert!(shown.contains(home.path(CODEX).to_str().unwrap()));
        assert!(!home.path("calls").exists());
        home.installs(codex).unwrap();
        let added = format!("mcp add datawicket -- {BRIDGE}\n");
        assert_eq!(home.read("calls"), added);
    }
    let home = Home::new();
    home.write((CODEX, &entry(&ours)));
    let program = home.path("missing");
    assert!(home.has_nothing_to_do(AgentProgram::Codex { program }));
}

#[test]
fn a_config_that_makes_no_sense_is_left_alone() {
    let twice = r#"{ "mcpServers": { "datawicket": {}, "datawicket": {} } }"#;
    for (file, config) in [
        (CODEX, "[mcp_servers"),
        (CODEX, "mcp_servers = 1"),
        (CLAUDE, "{"),
        (CLAUDE, twice),
    ] {
        let home = Home::new();
        home.write((file, config));
        let program = home.program("");
        let agent = match file {
            CODEX => AgentProgram::Codex { program },
            _ => usual_claude(program),
        };
        let refused = home.plan(agent);
        assert!(
            matches!(
                refused,
                Err(InstallError::NotUnderstood(_) | InstallError::Twice { .. })
            ),
            "{config}"
        );
    }
}

/// It would depend on the folder that this was started in.
#[test]
fn a_program_with_half_a_path_is_not_looked_for() {
    let home = Home::new();
    let program = "target/claude".into();
    let refused = home.plan(usual_claude(program));
    assert!(matches!(refused, Err(InstallError::NotFound(_))));
}

#[test]
fn a_program_finds_what_is_installed_next_to_it() {
    let home = Home::new();
    let program = home.program("");
    fs::copy(&program, home.path("node")).unwrap();
    let program = home.program(&format!("node next; {CLAUDE_WRITES}"));
    home.installs(usual_claude(program)).unwrap();
    assert_eq!(home.read("calls").lines().last(), Some("next"));
}

#[test]
fn a_command_that_fails_is_reported() {
    let home = Home::new();
    let program = home.program("yes no >&2 | head -c 1000000 >&2; exit 1");
    let refused = home.installs(usual_claude(program));
    assert!(matches!(refused, Err(InstallError::Refused(_))));
    let program = home.path("missing");
    let refused = home.installs(usual_claude(program));
    assert!(matches!(refused, Err(InstallError::NotStarted { .. })));
}
