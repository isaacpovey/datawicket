use std::{fs, io};

use nix::{errno::Errno, unistd::close};
use rquickjs::Ctx;
use rustix::process::{Resource, Rlimit, setrlimit};

/// Proof that the program gave up its rights. Nothing of the script's runs without it.
pub(crate) struct Isolated(());

/// macOS cannot open a socket and keep it from new programs in one step. So this program may
/// have inherited a file that the app was just opening, such as a connection to a database.
pub(crate) fn close_inherited_files() -> io::Result<()> {
    let open: Vec<i32> = fs::read_dir("/dev/fd")?
        .map(|file| {
            Ok(file?
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok()))
        })
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .filter(|file| *file > 2)
        .collect();
    for file in open {
        match close(file) {
            // The folder that was just read is closed already
            Ok(()) | Err(Errno::EBADF) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Takes away the right to open files, sockets and programs, for good. A script that finds a
/// bug in QuickJS is left with the socket to the app and calls that open nothing.
pub(crate) fn isolate(ctx: &Ctx<'_>) -> rquickjs::Result<Isolated> {
    // Reads the time zone, which is a file
    ctx.eval::<(), _>("new Date().getTimezoneOffset()")?;
    let nothing = || Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    for resource in [Resource::Nofile, Resource::Nproc, Resource::Fsize] {
        setrlimit(resource, nothing()).map_err(|error| rquickjs::Error::Io(error.into()))?;
    }
    Ok(Isolated(()))
}
