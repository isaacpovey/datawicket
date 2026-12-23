use std::{
    fs::{self, Permissions},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixStream,
    },
    path::Path,
    sync::Barrier,
    thread,
};

use datawicket_link::{DevelopmentLink, LinkError, LinkServer, TrustedBridge};
use tempfile::TempDir;
use tokio::runtime::Handle;

const SOCKET: &str = "datawicket.sock";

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
async fn planted_links_are_replaced_and_not_followed() {
    let folder = private_folder();
    let target = folder.path().join("target");
    for name in [SOCKET, "datawicket.sock.new"] {
        symlink(&target, folder.path().join(name)).unwrap();
    }
    let _server = bind(folder.path()).unwrap();
    assert!(!target.exists());
}

#[tokio::test]
async fn a_planted_file_is_kept() {
    let folder = private_folder();
    let file = folder.path().join(SOCKET);
    fs::write(&file, "kept").unwrap();
    assert!(matches!(bind(folder.path()), Err(LinkError::Socket(_))));
    assert_eq!(fs::read_to_string(file).unwrap(), "kept");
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
