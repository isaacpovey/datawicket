use std::{
    fs::{self, DirBuilder, File, Permissions, TryLockError},
    io,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{SocketAddr, UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use tokio::sync::mpsc;

use crate::error::AppError;

const LOCK_FILE: &str = "app.lock";
const SOCKET_FILE: &str = "open-window.sock";

/// Whether this process is the one copy that may run.
#[derive(Debug)]
pub enum Claim {
    First(FirstCopy),
    Another(OtherCopy),
}

#[derive(Debug)]
pub struct FirstCopy {
    /// Keep this until the app quits: dropping it lets another copy start. The system
    /// frees it after a crash.
    pub lock: File,
    pub requests: WindowRequests,
}

/// Other copies asking this one to open its window.
#[derive(Debug)]
pub struct WindowRequests(UnixListener);

#[derive(Debug)]
pub struct OtherCopy {
    socket: PathBuf,
}

/// Claims `folder` for this process, or finds that another copy has it.
pub fn claim(folder: &Path) -> Result<Claim, AppError> {
    let socket = folder.join(SOCKET_FILE);
    // Fails only for a path longer than a socket may have. The home folder is the part that varies.
    if SocketAddr::from_pathname(&socket).is_err() {
        return Err(AppError::HomePathTooLong(socket));
    }
    let lock = open_lock(folder).map_err(AppError::Folder)?;
    match lock.try_lock() {
        Ok(()) => Ok(Claim::First(FirstCopy {
            lock,
            requests: WindowRequests(listen(&socket).map_err(AppError::Folder)?),
        })),
        Err(TryLockError::WouldBlock) => Ok(Claim::Another(OtherCopy { socket })),
        Err(TryLockError::Error(error)) => Err(AppError::Folder(error)),
    }
}

fn open_lock(folder: &Path) -> io::Result<File> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK_FILE))
}

fn listen(socket: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

impl OtherCopy {
    /// Connecting is the whole request. Nothing is sent, so there is nothing to parse.
    pub fn ask_to_open_window(&self) -> Result<(), AppError> {
        UnixStream::connect(&self.socket)
            .map(drop)
            .map_err(AppError::OtherCopySilent)
    }
}

impl WindowRequests {
    /// Sends one item for each request. Ends after an error.
    pub async fn forward(self, requests: mpsc::Sender<io::Result<()>>) {
        if let Err(error) = self.forward_until_error(&requests).await {
            // Nobody is left to tell when the app is quitting.
            requests.send(Err(error)).await.ok();
        }
    }

    async fn forward_until_error(self, requests: &mpsc::Sender<io::Result<()>>) -> io::Result<()> {
        let listener = tokio::net::UnixListener::from_std(self.0)?;
        loop {
            listener.accept().await?;
            if requests.send(Ok(())).await.is_err() {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::runtime::Runtime;

    use super::*;
    use crate::bridge::Bridge;

    fn first(claim: Claim) -> FirstCopy {
        match claim {
            Claim::First(first) => first,
            Claim::Another(_) => panic!("another copy holds the lock"),
        }
    }

    #[test]
    fn a_second_copy_reaches_the_first() {
        let folder = tempfile::tempdir().unwrap();
        let runtime = Runtime::new().unwrap();
        let running = first(claim(folder.path()).unwrap());
        let mut requests = Bridge::new(runtime.handle().clone())
            .stream(|requests| running.requests.forward(requests));

        let Claim::Another(second) = claim(folder.path()).unwrap() else {
            panic!("two copies hold the lock");
        };
        second.ask_to_open_window().unwrap();

        assert!(matches!(
            gpui::block_on(requests.next()).unwrap(),
            Some(Ok(()))
        ));
    }

    #[test]
    fn the_app_stays_the_only_copy_after_it_stops_listening() {
        let folder = tempfile::tempdir().unwrap();
        let FirstCopy {
            lock: _lock,
            requests,
        } = first(claim(folder.path()).unwrap());
        let Claim::Another(second) = claim(folder.path()).unwrap() else {
            panic!("two copies hold the lock");
        };
        let (sender, receiver) = mpsc::channel(1);
        drop(receiver);
        second.ask_to_open_window().unwrap();
        Runtime::new().unwrap().block_on(requests.forward(sender));

        assert!(matches!(claim(folder.path()).unwrap(), Claim::Another(_)));
    }

    #[test]
    fn a_socket_left_by_a_crash_does_not_stop_the_next_launch() {
        let folder = tempfile::tempdir().unwrap();
        drop(first(claim(folder.path()).unwrap()));
        assert!(folder.path().join(SOCKET_FILE).exists());
        first(claim(folder.path()).unwrap());
    }

    #[test]
    fn a_data_folder_with_a_path_too_long_for_a_socket_is_refused_and_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let around = home.path().join("").join(SOCKET_FILE).as_os_str().len();
        let folder = |socket_bytes: usize| home.path().join("d".repeat(socket_bytes - around - 1));

        first(claim(&folder(103)).unwrap());
        assert!(matches!(
            claim(&folder(104)),
            Err(AppError::HomePathTooLong(socket)) if socket == folder(104).join(SOCKET_FILE)
        ));
        assert!(!folder(104).exists());
    }

    #[test]
    fn only_the_owner_can_reach_the_socket() {
        let folder = tempfile::tempdir().unwrap();
        fs::set_permissions(folder.path(), Permissions::from_mode(0o755)).unwrap();
        let _running = first(claim(folder.path()).unwrap());
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(folder.path()), 0o700);
        assert_eq!(mode(&folder.path().join(SOCKET_FILE)), 0o600);
    }
}
