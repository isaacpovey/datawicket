use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tempfile::TempDir;
use tokio::time::Instant;

use super::{Asks, SHOP, TEST_LIMIT, WAIT, call, finished, greeting, run_program};
use crate::{
    error::{ScriptError, StartError},
    limits::BUILD,
    program::{InstalledProgram, SandboxNeed},
    run::ScriptEvent,
    wire::{FromChild, frame},
};

/// A shell script in the place of `datawicket-script`. One that ends must first give the app
/// time to send it the script.
struct Impostor {
    folder: TempDir,
}

impl Impostor {
    fn new(commands: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let wait = frame(&call(SHOP, WAIT, &[]));
        for (name, content) in [
            ("hello", frame(&greeting(BUILD))),
            ("old", frame(&greeting(BUILD.wrapping_add(1)))),
            ("wait", wait),
            ("done", frame(&FromChild::Finished(Ok(())))),
            ("print", frame(&FromChild::Print("said".to_owned()))),
            (
                "program",
                format!("#!/bin/sh\ncd \"${{0%/*}}\"\n{commands}").into(),
            ),
        ] {
            fs::write(folder.path().join(name), content).unwrap();
        }
        let impostor = Self { folder };
        fs::set_permissions(impostor.path(), Permissions::from_mode(0o700)).unwrap();
        impostor
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("program")
    }

    async fn run(&self, time_limit: Duration) -> (Vec<ScriptEvent>, Arc<Asks>) {
        let program = InstalledProgram {
            path: self.path(),
            sandbox: SandboxNeed::Optional,
        };
        run_program(program, time_limit).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_does_not_greet_as_it_should_gets_no_script() {
    for (commands, reason) in [
        ("exit 0", StartError::Failed),
        ("/bin/cat print", StartError::Failed),
        ("/bin/cat old; exec /bin/sleep 60", StartError::OtherVersion),
        ("exec /bin/sleep 60", StartError::Failed),
    ] {
        let (events, _) = Impostor::new(commands).run(TEST_LIMIT).await;
        assert_eq!(events, [finished(reason)], "{commands}");
    }
}

#[tokio::test]
async fn a_program_that_cannot_start_is_told_from_one_that_is_missing() {
    let impostor = Impostor::new("");
    fs::set_permissions(impostor.path(), Permissions::from_mode(0o600)).unwrap();
    let (events, _) = impostor.run(TEST_LIMIT).await;
    assert_eq!(events, [finished(StartError::Failed)]);
    fs::remove_file(impostor.path()).unwrap();
    let (events, _) = impostor.run(TEST_LIMIT).await;
    assert_eq!(events, [finished(StartError::Missing)]);
}

/// It ignores that the app hangs up, and the signals it can ignore.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_program_is_killed_at_the_time_limit() {
    let impostor = Impostor::new(
        "trap '' HUP INT TERM PIPE
        /bin/echo $$ > id
        /bin/cat hello
        while :; do :; done",
    );
    let time_limit = Duration::from_secs(1);
    let (events, _) = impostor.run(time_limit).await;
    assert_eq!(events, [finished(ScriptError::TimedOut(time_limit))]);

    let id = fs::read_to_string(impostor.folder.path().join("id")).unwrap();
    let id = rustix::process::Pid::from_raw(id.trim().parse().unwrap()).unwrap();
    let found = rustix::process::test_kill_process(id);
    assert_eq!(found, Err(rustix::io::Errno::SRCH));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_gets_nothing_from_the_environment() {
    let commands =
        "[ -z \"$CARGO_MANIFEST_DIR$USER\" ] && /bin/cat hello; /bin/sleep 0.5; exec /bin/cat done";
    let (events, _) = Impostor::new(commands).run(TEST_LIMIT).await;
    assert_eq!(events, [ScriptEvent::Finished(Ok(()))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_message_ends_the_script() {
    let (events, _) = Impostor::new("/bin/cat hello; exec /bin/cat /dev/zero")
        .run(TEST_LIMIT)
        .await;
    assert_eq!(events, [finished(ScriptError::EngineFailed)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_dies_during_a_call_gives_the_call_up() {
    let started = Instant::now();
    let (events, asks) = Impostor::new("/bin/cat hello; /bin/sleep 0.5; exec /bin/cat print wait")
        .run(TEST_LIMIT)
        .await;
    let said = ScriptEvent::Print("said".to_owned());
    assert_eq!(events, [said, finished(ScriptError::EngineFailed)]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(*asks.methods.lock().unwrap(), ["wait"]);
    assert_eq!(asks.abandoned.load(Ordering::SeqCst), 1);
}
