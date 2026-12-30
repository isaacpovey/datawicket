use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, ExitStatus, Stdio},
};

use super::{commands::CLAUDE_WRITES, cursor::CURSOR, home::Home};

const BRIDGE: &str = env!("CARGO_BIN_EXE_datawicket-mcp");

fn answers((home, arguments, answer): (&Home, &[&str], &str)) -> ExitStatus {
    answers_from(BRIDGE.as_ref(), (home, arguments, answer))
}

fn answers_from(bridge: &Path, (home, arguments, answer): (&Home, &[&str], &str)) -> ExitStatus {
    let mut bridge = Command::new(bridge)
        .args(arguments)
        .env("HOME", home.path(""))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // It may have ended without a question.
    bridge
        .stdin
        .take()
        .unwrap()
        .write_all(answer.as_bytes())
        .ok();
    bridge.wait().unwrap()
}

#[test]
fn nothing_is_written_without_a_yes() {
    let install = ["--install", "cursor"];
    let home = Home::new();
    for answer in ["", "\n", "n\n", "what\n"] {
        assert!(answers((&home, &install, answer)).success());
        assert!(!home.path(CURSOR).exists());
    }
    assert!(answers((&home, &install, "y\n")).success());
    let written = home.read(CURSOR);
    assert!(written.contains(BRIDGE));
    assert!(answers((&home, &install, "")).success());
    assert_eq!(home.read(CURSOR), written);
}

/// Homebrew links it into a folder for programs, and the app's own Install button writes down
/// where it is inside the app.
#[test]
fn a_link_to_it_writes_down_where_it_really_is() {
    let home = Home::new();
    let link = home.path("linked");
    symlink(BRIDGE, &link).unwrap();
    assert!(answers_from(&link, (&home, &["--install", "cursor"], "y\n")).success());
    let through_link = home.read(CURSOR);
    assert!(!through_link.contains(link.to_str().unwrap()));
    assert!(answers((&home, &["--install", "cursor"], "")).success());
    assert_eq!(home.read(CURSOR), through_link);
}

#[test]
fn other_arguments_are_refused() {
    let home = Home::new();
    for arguments in [&["--install"][..], &["--install", "vim"], &["--help"]] {
        assert!(!answers((&home, arguments, "y\n")).success());
    }
}

/// Whoever starts it may stand in a folder that somebody else filled.
#[test]
fn only_whole_folders_of_the_path_are_searched_and_nothing_runs_unasked() {
    let home = Home::new();
    let planted = home.path("planted");
    let (here, bin) = (planted.join("claude"), home.path("bin"));
    fs::create_dir(&planted).unwrap();
    fs::create_dir(&bin).unwrap();
    let fake = home.program("");
    fs::copy(&fake, &here).unwrap();
    let answers = |answer: &str| {
        let mut bridge = Command::new(BRIDGE)
            .args(["--install", "claude"])
            .current_dir(&planted)
            .env("HOME", home.path(""))
            .env("CLAUDE_CONFIG_DIR", &planted)
            .env("PATH", format!(":.:{}:/usr/bin:/bin", bin.display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut asked = bridge.stdin.take().unwrap();
        asked.write_all(answer.as_bytes()).ok();
        drop(asked);
        let output = bridge.wait_with_output().unwrap();
        (output.status, String::from_utf8(output.stdout).unwrap())
    };
    assert!(!answers("y\n").0.success());
    let calls = || home.path("calls").exists();
    assert!(!calls());

    let found = home.program(&format!(
        r#"echo "[$CLAUDE_CONFIG_DIR]" >> "$HOME/calls"; {CLAUDE_WRITES}"#
    ));
    fs::copy(found, bin.join("claude")).unwrap();
    let (status, shown) = answers("n\n");
    assert!(status.success());
    assert!(shown.contains(bin.join("claude").to_str().unwrap()));
    assert!(!calls());
    assert!(answers("y\n").0.success());
    assert!(home.read("calls").ends_with("[]\n"));
}
