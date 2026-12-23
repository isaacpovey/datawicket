use std::{
    fs::{self, DirBuilder, Permissions},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::Barrier,
    thread,
};

use datawicket_link::{DevelopmentLink, LinkError, LinkServer, TrustedBridge};
use tempfile::TempDir;
use tokio::runtime::Handle;

const SOCKET: &str = "datawicket.sock";
const UNFINISHED_SOCKET: &str = "datawicket.new";

fn private_folder() -> TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn bind(folder: &Path) -> Result<LinkServer, LinkError> {
    LinkServer::bind_for_development(DevelopmentLink {
        folder,
        trusted: TrustedBridge::AtPath("/nowhere".into()),
    })
}

#[tokio::test]
async fn only_this_user_can_open_the_socket() {
    let folder = private_folder();
    let _server = bind(folder.path()).unwrap();
    let socket = fs::metadata(folder.path().join(SOCKET)).unwrap();
    assert_eq!(socket.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn a_folder_that_others_can_open_is_refused() {
    let folder = private_folder();
    fs::set_permissions(folder.path(), Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(bind(folder.path()), Err(LinkError::SharedFolder)));
}

#[tokio::test]
async fn a_socket_left_by_a_crash_is_replaced() {
    let folder = private_folder();
    drop(bind(folder.path()).unwrap());
    assert!(UnixStream::connect(folder.path().join(SOCKET)).is_err());
    let _server = bind(folder.path()).unwrap();
    assert!(UnixStream::connect(folder.path().join(SOCKET)).is_ok());
}

#[tokio::test]
async fn a_socket_that_answers_is_left_alone() {
    let folder = private_folder();
    let running = bind(folder.path()).unwrap();
    assert!(matches!(bind(folder.path()), Err(LinkError::AnotherCopy)));
    let _caller = UnixStream::connect(folder.path().join(SOCKET)).unwrap();
    assert!(running.accept().await.is_ok());
}

#[tokio::test]
async fn a_planted_link_is_replaced_and_not_followed() {
    let folder = private_folder();
    let target = folder.path().join("target");
    symlink(&target, folder.path().join(SOCKET)).unwrap();
    let _server = bind(folder.path()).unwrap();
    assert!(!target.exists());
}

#[tokio::test]
async fn a_socket_left_half_made_is_replaced() {
    let folder = private_folder();
    drop(UnixListener::bind(folder.path().join(UNFINISHED_SOCKET)).unwrap());
    assert!(bind(folder.path()).is_ok());
}

#[tokio::test]
async fn files_that_are_not_sockets_are_kept() {
    for name in [SOCKET, UNFINISHED_SOCKET] {
        let folder = private_folder();
        let file = folder.path().join(name);
        fs::write(&file, "kept").unwrap();
        assert!(matches!(bind(folder.path()), Err(LinkError::Socket(_))));
        assert_eq!(fs::read_to_string(file).unwrap(), "kept", "{name}");
    }
}

#[tokio::test]
async fn a_link_in_place_of_a_half_made_socket_is_refused() {
    let folder = private_folder();
    let target = folder.path().join("target");
    let link = folder.path().join(UNFINISHED_SOCKET);
    symlink(&target, &link).unwrap();
    assert!(matches!(bind(folder.path()), Err(LinkError::Socket(_))));
    assert!(link.is_symlink());
    assert!(!target.exists());
}

/// macOS allows 103 bytes.
#[tokio::test]
async fn the_longest_path_that_macos_allows_works() {
    let outer = private_folder();
    let room = 103 - outer.path().as_os_str().len() - "//".len() - SOCKET.len();
    let folder = outer.path().join("a".repeat(room));
    DirBuilder::new().mode(0o700).create(&folder).unwrap();
    let _server = bind(&folder).unwrap();
    assert_eq!(folder.join(SOCKET).as_os_str().len(), 103);
    assert!(UnixStream::connect(folder.join(SOCKET)).is_ok());
}

#[tokio::test]
async fn one_of_two_copies_that_start_together_wins() {
    let runtime = Handle::current();
    for _ in 0..200 {
        let folder = private_folder();
        drop(bind(folder.path()).unwrap());
        let start = Barrier::new(2);
        let copy = || {
            let _inside = runtime.enter();
            start.wait();
            bind(folder.path())
        };
        let copies = thread::scope(|scope| {
            [scope.spawn(copy), scope.spawn(copy)].map(|copy| copy.join().unwrap())
        });
        assert!(matches!(
            copies,
            [Ok(_), Err(LinkError::AnotherCopy)] | [Err(LinkError::AnotherCopy), Ok(_)]
        ));
    }
}
