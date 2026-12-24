//! The sandbox comes from a signature, which nothing that cargo builds has.

use std::{
    env, fs,
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use rquickjs::{Context, Runtime};
use rustix::process::{getppid, test_kill_process};
use tempfile::TempDir;
use tokio::time::Instant;

use super::{TEST_LIMIT, finished, run_program};
use crate::{
    child::isolation::{isolate, sandbox},
    error::StartError,
    program::{InstalledProgram, SandboxNeed, installed_program},
    run::ScriptEvent,
    wire::Sandbox,
};

/// macOS makes a folder in `~/Library/Containers` with this name.
const IDENTIFIER: &str = "io.github.isaacpovey.datawicket.script-test";
const ENTITLEMENTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/sandbox/entitlements.plist");
const FOLDER: &str = "DATAWICKET_TEST_FOLDER";
const PORT: &str = "DATAWICKET_TEST_PORT";

struct SignedCopy {
    folder: TempDir,
}

impl SignedCopy {
    fn new(program: &Path, options: &[&str]) -> Self {
        let copy = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        fs::copy(program, copy.path()).unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--identifier", IDENTIFIER])
            .args(options)
            .arg(copy.path())
            .output()
            .unwrap();
        assert!(signed.status.success(), "{signed:?}");
        copy
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("program")
    }

    async fn run(&self) -> Vec<ScriptEvent> {
        let program = InstalledProgram {
            path: self.path(),
            sandbox: SandboxNeed::Required,
        };
        run_program(program, TEST_LIMIT).await.0
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_signed_for_the_sandbox_runs_scripts() {
    let program = installed_program().unwrap().path;
    let signed = SignedCopy::new(&program, &["--entitlements", ENTITLEMENTS]);
    let mut fastest = Duration::MAX;
    // The first start is slower, because macOS checks the program
    for _ in 0..10 {
        let started = Instant::now();
        assert_eq!(signed.run().await, [ScriptEvent::Finished(Ok(()))]);
        fastest = fastest.min(started.elapsed());
    }
    assert!(fastest < Duration::from_millis(50), "took {fastest:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_runs_nothing_in_a_program_without_the_sandbox() {
    let program = installed_program().unwrap().path;
    let signed = SignedCopy::new(&program, &[]);
    assert_eq!(signed.run().await, [finished(StartError::NotSandboxed)]);
}

/// The next test runs it in the sandbox. It has the signature of the program, whose own code
/// does none of this.
#[ignore = "only works in the sandbox"]
#[test]
fn stands_in_for_a_hijacked_script() {
    let folder = PathBuf::from(env::var_os(FOLDER).unwrap());
    let port = env::var(PORT).unwrap().parse().unwrap();
    let assert_refused_by_the_sandbox = || {
        let file = folder.join("file");
        let refused = Some(ErrorKind::PermissionDenied);
        let renamed = fs::rename(&file, folder.join("other"));
        assert_eq!(renamed.err().map(|error| error.kind()), refused);
        let removed = fs::remove_file(&file);
        assert_eq!(removed.err().map(|error| error.kind()), refused);
        let made = fs::create_dir(folder.join("new"));
        assert_eq!(made.err().map(|error| error.kind()), refused);
        assert!(test_kill_process(getppid().unwrap()).is_err());
    };
    assert_eq!(sandbox(), Sandbox::On);
    assert_refused_by_the_sandbox();
    assert!(fs::read(folder.join("file")).is_err());
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());

    let context = Context::full(&Runtime::new().unwrap()).unwrap();
    context.with(|ctx| isolate(&ctx).map(drop)).unwrap();
    assert_refused_by_the_sandbox();
}

#[test]
fn the_sandbox_keeps_files_network_and_other_programs_from_a_script() {
    let program = env::current_exe().unwrap();
    let signed = SignedCopy::new(&program, &["--entitlements", ENTITLEMENTS]);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("file");
    fs::write(&file, "kept").unwrap();
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let hijacked = Command::new(signed.path())
        .args(["--ignored", "--exact"])
        .arg("hostile::sandbox::stands_in_for_a_hijacked_script")
        .env(FOLDER, folder.path())
        .env(PORT, server.local_addr().unwrap().port().to_string())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&hijacked.stdout);
    assert!(hijacked.status.success(), "{hijacked:?}");
    assert!(said.contains("1 passed"), "{said}");
    assert_eq!(fs::read_to_string(file).unwrap(), "kept");
}
