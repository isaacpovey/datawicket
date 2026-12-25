use std::{
    env,
    path::{Path, PathBuf},
};

use nix::unistd::{Uid, User};

use crate::error::AppError;

/// Release builds keep passwords in the Keychain, which macOS finds by the user and not by
/// `HOME`. With another `HOME`, two data folders would share the same passwords.
pub fn home_folder() -> Result<PathBuf, AppError> {
    let home = env::home_dir().ok_or(AppError::NoHomeFolder)?;
    if cfg!(debug_assertions) {
        return Ok(home);
    }
    let user = User::from_uid(Uid::current()).ok().flatten();
    let user = user.ok_or(AppError::NoHomeFolder)?;
    is_same_folder(&home, &user.dir)
        .then_some(home)
        .ok_or(AppError::OtherHomeFolder)
}

fn is_same_folder(one: &Path, other: &Path) -> bool {
    matches!((one.canonicalize(), other.canonicalize()), (Ok(one), Ok(other)) if one == other)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn only_a_folder_that_leads_to_the_same_place_is_the_same() {
        let folder = TempDir::new().unwrap();
        let link = folder.path().join("link");
        symlink(folder.path(), &link).unwrap();
        for (home, expected) in [
            (folder.path(), true),
            (&*link, true),
            (Path::new("/"), false),
            (&*folder.path().join("missing"), false),
        ] {
            assert_eq!(is_same_folder(home, folder.path()), expected, "{home:?}");
        }
    }
}
