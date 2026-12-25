use std::{env, ffi::OsStr, fs, process::Command};

use datawicket_core::agent::AgentIdentity;
use datawicket_link::IdentityError;

use crate::support::{App, BRIDGE};

/// This test program is signed ad hoc, like everything the Rust compiler makes, and is the
/// parent of the bridge.
#[tokio::test]
async fn a_program_signed_ad_hoc_is_unverified() {
    let app = App::start();
    let _bridge = app.run(BRIDGE, []);
    let caller = app.identify_next().await.unwrap().caller;

    let AgentIdentity::Unverified {
        path,
        code_hash,
        script: None,
    } = caller.identity
    else {
        panic!("{:?}", caller.identity);
    };
    let this_program = env::current_exe().unwrap().canonicalize().unwrap();
    assert_eq!(path, this_program);
    assert_eq!(caller.path, this_program);
    assert_eq!(
        caller.name,
        this_program.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(caller.signer, None);
    assert!(!code_hash.is_empty());
}

#[tokio::test]
async fn apple_shells_between_the_agent_and_the_bridge_are_skipped() {
    let app = App::start();
    let _direct = app.run(BRIDGE, []);
    let direct = app.identify_next().await.unwrap().caller;

    for shell in ["/bin/sh", "/bin/bash", "/bin/zsh"] {
        let nested = format!("{shell} -c '\"$BRIDGE\"; true'; true");
        let _shell = app.run(shell, [OsStr::new("-c"), OsStr::new(&nested)]);
        let through_shells = app.identify_next().await.unwrap().caller;
        assert_eq!(through_shells.identity, direct.identity, "{shell}");
    }
}

const STAND_IN: &str = "programs::stands_in_for_an_agent";

/// Not a test of its own. [`App::run`] sets the variable for a copy of this program.
#[test]
fn stands_in_for_an_agent() {
    if env::var_os("DATAWICKET_DEV_LINK_FOLDER").is_some() {
        Command::new(BRIDGE).status().unwrap();
    }
}

#[tokio::test]
async fn a_copy_signed_ad_hoc_cannot_pass_for_another_agent() {
    let app = App::start();
    let copy = app.path("claude");
    fs::copy(env::current_exe().unwrap(), &copy).unwrap();
    let start = || app.run(&copy, [OsStr::new("--exact"), OsStr::new(STAND_IN)]);

    let running = start();
    let first = app.identify_next().await.unwrap().caller.identity;
    drop(running);

    let signed = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .args(["--identifier", "com.anthropic.claude-code"])
        .arg(&copy)
        .output()
        .unwrap();
    assert!(signed.status.success());
    let _running = start();
    let second = app.identify_next().await.unwrap().caller;
    assert_ne!(second.identity, first);
    assert!(matches!(second.identity, AgentIdentity::Unverified { .. }));
    assert_eq!(second.name, "claude");
    assert_eq!(second.signer, None);
}

#[tokio::test]
async fn a_program_whose_file_was_replaced_while_it_runs_is_refused() {
    let app = App::start();
    let copy = app.path("agent");
    fs::copy(env::current_exe().unwrap(), &copy).unwrap();
    let _running = app.run(&copy, [OsStr::new("--exact"), OsStr::new(STAND_IN)]);
    let connection = app.accept().await;

    fs::copy("/bin/ls", app.path("other")).unwrap();
    fs::rename(app.path("other"), &copy).unwrap();
    assert!(matches!(
        connection.identify().await,
        Err(IdentityError::InvalidSignature)
    ));
}

/// Otherwise letting in one script lets in all of them.
#[tokio::test]
async fn an_interpreter_without_a_script_is_not_let_in_as_a_program() {
    let app = App::start();
    for name in ["lua5.4", "luajit", "pwsh", "tcsh", "dotnet", "nodejs"] {
        let copy = app.path(name);
        fs::copy(env::current_exe().unwrap(), &copy).unwrap();
        let _running = app.run(&copy, [OsStr::new("--exact"), OsStr::new(STAND_IN)]);
        let identified = app.identify_next().await;
        assert!(
            matches!(identified, Err(IdentityError::NoScript)),
            "{name}: {identified:?}"
        );
    }
}
