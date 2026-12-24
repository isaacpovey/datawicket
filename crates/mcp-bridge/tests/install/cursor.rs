use std::{
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
};

use datawicket_mcp::{AgentProgram, Install, InstallError, Plan};

use super::home::{BRIDGE, Home};

pub const CURSOR: &str = ".cursor/mcp.json";

#[test]
fn cursors_file_keeps_everything_else() {
    let server = format!(
        r#""datawicket": {{
      "command": "{BRIDGE}"
    }}"#
    );
    let cases = [
        (
            // Comments, order, spacing and a server of its own.
            "{\n  // mine\n  \"z\": 1.50,\n  \"mcpServers\": {\n    \"b\": { \"command\": \"b\" } // why\n  },\n  \"a\": [ 1,2 ]\n}\n".to_owned(),
            format!("{{\n  // mine\n  \"z\": 1.50,\n  \"mcpServers\": {{\n    \"b\": {{ \"command\": \"b\" }}, // why\n    {server}\n  }},\n  \"a\": [ 1,2 ]\n}}\n"),
        ),
        (
            r#"{ "mcpServers": { "datawicket": { "command": "/old", "env": { "A": "1" } } } }"#.to_owned(),
            format!(r#"{{ "mcpServers": {{ {server} }} }}"#),
        ),
    ];
    for (before, after) in cases {
        let home = Home::new();
        home.write((CURSOR, &before));
        let plan = home.plan(AgentProgram::Cursor).unwrap();
        assert_eq!(home.read(CURSOR), before);
        let Plan::Change(change) = plan else {
            panic!("nothing to do")
        };
        assert!(change.description.contains(BRIDGE));
        change.apply().unwrap();
        assert_eq!(home.read(CURSOR), after);
        assert!(home.has_nothing_to_do(AgentProgram::Cursor));
    }
}

#[test]
fn cursors_file_is_made_when_there_is_none() {
    for before in [None, Some(""), Some("{}")] {
        let home = Home::new();
        if let Some(before) = before {
            home.write((CURSOR, before));
        }
        home.installs(AgentProgram::Cursor).unwrap();
        assert!(home.has_nothing_to_do(AgentProgram::Cursor));
        let files = fs::read_dir(home.path(".cursor")).unwrap();
        assert_eq!(files.count(), 1);
    }
}

#[test]
fn a_file_that_makes_no_sense_stays_as_it_is() {
    for before in [
        "{",
        "[]",
        r#"{ "mcpServers": [] }"#,
        r#"{ "mcpServers": { "datawicket": 1 } }"#,
        "// \"mcpServers\"\n{ \"mcpServers\": {} ",
    ] {
        let home = Home::new();
        home.write((CURSOR, before));
        let refused = home.plan(AgentProgram::Cursor);
        assert!(
            matches!(refused, Err(InstallError::NotUnderstood(_))),
            "{before}"
        );
        assert_eq!(home.read(CURSOR), before);
    }
}

#[test]
fn a_link_stays_a_link_and_permissions_stay() {
    let home = Home::new();
    home.write(("elsewhere.json", "{}"));
    let mode = Permissions::from_mode(0o640);
    fs::set_permissions(home.path("elsewhere.json"), mode).unwrap();
    fs::create_dir(home.path(".cursor")).unwrap();
    symlink("../elsewhere.json", home.path(CURSOR)).unwrap();
    home.installs(AgentProgram::Cursor).unwrap();
    assert!(home.path(CURSOR).is_symlink());
    assert!(home.read("elsewhere.json").contains(BRIDGE));
    let mode = home
        .path("elsewhere.json")
        .metadata()
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o640);

    fs::remove_file(home.path("elsewhere.json")).unwrap();
    let refused = home.plan(AgentProgram::Cursor);
    assert!(matches!(refused, Err(InstallError::File { .. })));
    assert!(home.path(CURSOR).is_symlink());
}

#[test]
fn what_changed_since_it_was_shown_is_not_overwritten() {
    let home = Home::new();
    let Plan::Change(change) = home.plan(AgentProgram::Cursor).unwrap() else {
        panic!("nothing to do")
    };
    home.write((CURSOR, r#"{ "new": 1 }"#));
    assert!(matches!(change.apply(), Err(InstallError::Changed(_))));
    assert_eq!(home.read(CURSOR), r#"{ "new": 1 }"#);
}

/// Which one counts is up to Cursor.
#[test]
fn a_file_with_two_of_the_same_stays_as_it_is() {
    for before in [
        r#"{ "mcpServers": {}, "mcpServers": {} }"#,
        r#"{ "mcpServers": {}, "mcp\u0053ervers": {} }"#,
        r#"{ "mcpServers": { "datawicket": {}, "datawicket": {} } }"#,
    ] {
        let home = Home::new();
        home.write((CURSOR, before));
        let refused = home.plan(AgentProgram::Cursor);
        assert!(
            matches!(refused, Err(InstallError::Twice { .. })),
            "{before}"
        );
        assert_eq!(home.read(CURSOR), before);
    }
}

#[test]
fn what_is_shown_is_what_is_written_and_what_is_dropped() {
    let old = r#"{ "url": "https://example.com", /* mine */ "env": { "A": "1" } }"#;
    let home = Home::new();
    home.write((
        CURSOR,
        &format!(r#"{{ "mcpServers": {{ "datawicket": {old} }} }}"#),
    ));
    let install = Install {
        agent: AgentProgram::Cursor,
        bridge: r#"/Applications/a "b" \c/datawicket-mcp"#.into(),
        home: home.path(""),
    };
    let Ok(Plan::Change(change)) = install.plan() else {
        panic!("nothing to do")
    };
    assert!(change.description.contains(old));
    let shown = change.description.clone();
    change.apply().unwrap();
    let written = home.read(CURSOR);
    let entry = written.strip_prefix(r#"{ "mcpServers": { "#).unwrap();
    let entry = entry.strip_suffix(" } }").unwrap();
    assert!(shown.contains(entry), "{entry}");
    assert!(!written.contains("example.com"));
}

#[test]
fn an_old_entry_cannot_write_to_the_terminal() {
    let home = Home::new();
    let old = "{ \"url\": \"a\u{1b}[2Jb\u{9b}c\u{202e}d\" }";
    home.write((
        CURSOR,
        &format!(r#"{{ "mcpServers": {{ "datawicket": {old} }} }}"#),
    ));
    let shown = home.shown(AgentProgram::Cursor);
    assert!(shown.contains(r"a\u001b[2Jb\u009bc\u202ed"), "{shown}");
}

#[test]
fn the_folder_is_made_or_followed() {
    let home = Home::new();
    assert!(!home.path(".cursor").exists());
    home.installs(AgentProgram::Cursor).unwrap();
    assert!(home.has_nothing_to_do(AgentProgram::Cursor));

    let home = Home::new();
    fs::create_dir(home.path("elsewhere")).unwrap();
    symlink("elsewhere", home.path(".cursor")).unwrap();
    let real = home.path("elsewhere").canonicalize().unwrap();
    let shown = home.shown(AgentProgram::Cursor);
    assert!(shown.contains(real.join("mcp.json").to_str().unwrap()));
    home.installs(AgentProgram::Cursor).unwrap();
    assert!(home.read("elsewhere/mcp.json").contains(BRIDGE));
}
