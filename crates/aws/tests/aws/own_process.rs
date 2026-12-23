use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

use tempfile::TempDir;
use tokio::runtime::Builder;

const HOME_OF_CHILD: &str = "DATAWICKET_TEST_HOME";

/// AWS code reads its settings from the process environment, which all tests share. This runs
/// `test` again in a process of its own, where only `HOME`, `PATH` and `variables` are set.
/// `test` is the full name, because a wrong one would run nothing.
pub fn in_own_process(test: &str, variables: &[(&str, &str)], body: impl AsyncFnOnce(&Path)) {
    if let Some(home) = env::var_os(HOME_OF_CHILD) {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        return runtime.block_on(body(&PathBuf::from(home)));
    }
    let home = TempDir::new().unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env_clear()
        .envs(variables.iter().copied())
        .env("HOME", home.path())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.path().join("bin").display()),
        )
        .env(HOME_OF_CHILD, home.path())
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("1 passed"),
        "{printed}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
