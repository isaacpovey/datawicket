use std::{
    fs::{self, File, Permissions, TryLockError},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use crate::{error::LinkError, platform::macos};

const SOCKET_FILE: &str = "datawicket.sock";
/// No longer than the final name, so any folder that fits one fits both.
const UNFINISHED_SOCKET_FILE: &str = "datawicket.new";

/// Connects the bridge to the app. `None` means that no app is listening.
pub fn connect_to_app() -> io::Result<Option<UnixStream>> {
    connect(&socket_folder()?.join(SOCKET_FILE))
}

/// In a debug build, `DATAWICKET_DEV_LINK_FOLDER` moves the socket to another folder.
pub fn socket_folder() -> io::Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("DATAWICKET_DEV_LINK_FOLDER") {
        return Ok(folder.into());
    }
    macos::user_temp_folder()
}

fn connect(socket: &Path) -> io::Result<Option<UnixStream>> {
    match UnixStream::connect(socket) {
        Ok(stream) => Ok(Some(stream)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Takes the place of a socket that nothing answers on.
pub fn listen(folder: &Path) -> Result<UnixListener, LinkError> {
    // Held until this returns, so two copies cannot both find the old socket dead. The folder
    // itself is locked because macOS deletes files from it that were not used for three days.
    let lock = open_private_folder(folder)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(LinkError::AnotherCopy),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    let socket = folder.join(SOCKET_FILE);
    if connect(&socket)?.is_some() {
        return Err(LinkError::AnotherCopy);
    }
    // Moved into place once only this user can open it. A link planted there is replaced and
    // not followed.
    let unfinished = folder.join(UNFINISHED_SOCKET_FILE);
    remove_leftover_socket(&unfinished)?;
    let listener = UnixListener::bind(&unfinished)?;
    fs::set_permissions(&unfinished, Permissions::from_mode(0o600))?;
    fs::rename(&unfinished, &socket)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn remove_leftover_socket(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_socket() => fs::remove_file(path),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn open_private_folder(folder: &Path) -> Result<File, LinkError> {
    let folder = File::open(folder)?;
    let details = folder.metadata()?;
    let is_private = details.uid() == macos::own_user() && details.mode() & 0o077 == 0;
    is_private.then_some(folder).ok_or(LinkError::SharedFolder)
}
