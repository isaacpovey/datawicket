use std::{ffi::OsStr, fs, io::Write, path::PathBuf, process::Command, thread};

use datawicket_core::agent::{AgentIdentity, ScriptIdentity};
use datawicket_link::IdentityError;

use crate::support::App;

const START_BRIDGE: &str = "system $ENV{BRIDGE};";

fn script_of(identity: AgentIdentity) -> ScriptIdentity {
    let AgentIdentity::Unverified {
        script: Some(script),
        ..
    } = identity
    else {
        panic!("{identity:?}");
    };
    script
}

/// Needs `node`.
#[tokio::test]
async fn a_node_script_is_unverified_and_changes_when_it_is_edited() {
    let app = App::start();
    let start_bridge =
        "require('child_process').spawnSync(process.env.BRIDGE, { stdio: 'inherit' });";
    let script = app.write("agent.js", start_bridge);

    let running = app.run("node", [script.as_os_str()]);
    let before = app.identify_next().await.unwrap().caller.identity;
    drop(running);
    let running = app.run("node", [script.as_os_str()]);
    let again = app.identify_next().await.unwrap().caller.identity;
    drop(running);
    assert_eq!(before, again);

    fs::write(&script, format!("{start_bridge} // edited")).unwrap();
    let _running = app.run("node", [script.as_os_str()]);
    let after = app.identify_next().await.unwrap().caller.identity;
    assert_ne!(before, after);
    let (before, after) = (script_of(before), script_of(after));
    assert_eq!(before.path, script.canonicalize().unwrap());
    assert_eq!(after.path, before.path);
}

#[tokio::test]
async fn a_relative_script_is_found_from_the_agents_working_folder() {
    let app = App::start();
    let script = app.write("agent.pl", START_BRIDGE);
    let start = format!(
        "cd '{}' && exec /usr/bin/perl ./agent.pl",
        app.path("").display()
    );
    let _running = app.run("/bin/sh", [OsStr::new("-c"), OsStr::new(&start)]);
    let identity = app.identify_next().await.unwrap().caller.identity;
    assert_eq!(script_of(identity).path, script.canonicalize().unwrap());
}

#[tokio::test]
async fn an_interpreter_without_a_known_script_is_refused() {
    let app = App::start();
    let known = app.write("known.pl", "");
    for arguments in [
        [
            OsStr::new("-e"),
            OsStr::new(START_BRIDGE),
            known.as_os_str(),
        ],
        [OsStr::new("-w"), OsStr::new("-e"), OsStr::new(START_BRIDGE)],
    ] {
        let _running = app.run("/usr/bin/perl", arguments);
        assert!(matches!(
            app.identify_next().await,
            Err(IdentityError::NoScript)
        ));
    }
}

#[tokio::test]
async fn a_script_edited_while_it_runs_is_refused() {
    let app = App::start();
    let script = app.write("agent.pl", START_BRIDGE);
    let _running = app.run_perl(&script);
    let connection = app.accept().await;
    fs::write(&script, "# something harmless").unwrap();
    assert!(matches!(
        connection.identify().await,
        Err(IdentityError::ScriptChanged)
    ));
}

#[tokio::test]
async fn a_script_read_from_a_pipe_is_refused() {
    let app = App::start();
    let pipe: PathBuf = app.path("agent.pl");
    let made = Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let _running = app.run_perl(&pipe);
    let writing = thread::spawn(move || {
        let mut pipe = fs::File::options().write(true).open(pipe).unwrap();
        pipe.write_all(START_BRIDGE.as_bytes()).unwrap();
    });
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::NoScript)
    ));
    writing.join().unwrap();
}
