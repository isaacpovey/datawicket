use std::{
    env,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use crate::error::AwsError;

const HOMEBREW_AND_INSTALLERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// Apps opened from Finder do not get the shell's `PATH`, so this also looks where tools are
/// usually installed.
pub fn find_tool(name: &'static str) -> Result<PathBuf, AwsError> {
    locate(name).ok_or(AwsError::MissingTool(name))
}

/// An absolute path stays as it is.
pub(crate) fn locate(program: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .chain(HOMEBREW_AND_INSTALLERS.map(PathBuf::from))
        .chain(env::home_dir().map(|home| home.join(".local/bin")))
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}
