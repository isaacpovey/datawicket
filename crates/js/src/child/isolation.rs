use std::{fs, io};

use nix::{errno::Errno, unistd::close};
use rquickjs::Ctx;
use rustix::process::{Resource, Rlimit, getppid, setrlimit, test_kill_process};

use crate::wire::Sandbox;

/// Proof that the program gave up its rights. Nothing of the script's runs without it.
pub(crate) struct Isolated(());

/// Tries something harmless that only the sandbox refuses: asking whether the app is there.
pub(crate) fn sandbox() -> Sandbox {
    match getppid().map(test_kill_process) {
        Some(Err(rustix::io::Errno::PERM)) => Sandbox::On,
        Some(Ok(()) | Err(_)) | None => Sandbox::Off,
    }
}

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

/// Takes away the right to open files, sockets and programs, for good. The sandbox would let a
/// script that finds a bug in QuickJS read some files and start programs.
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

#[cfg(test)]
mod tests {
    use std::{env, fs, os::unix::net::UnixStream, process::Command};

    use rquickjs::{Context, Runtime};
    use rustix::process::{Resource, Rlimit, setrlimit};

    use super::isolate;

    /// Gives up its rights for good, so the next test runs it in a process of its own.
    #[ignore = "only works in a process of its own"]
    #[test]
    fn stands_in_for_a_hijacked_script() {
        let context = Context::full(&Runtime::new().unwrap()).unwrap();
        context.with(|ctx| isolate(&ctx).map(drop)).unwrap();

        assert!(fs::read("/etc/hosts").is_err());
        assert!(UnixStream::pair().is_err());
        assert!(Command::new("/usr/bin/true").status().is_err());
        for resource in [Resource::Nofile, Resource::Nproc, Resource::Fsize] {
            let more = Rlimit {
                current: Some(1),
                maximum: Some(1),
            };
            assert!(setrlimit(resource, more).is_err(), "{resource:?}");
        }
    }

    #[test]
    fn an_isolated_program_opens_and_starts_nothing_and_cannot_go_back() {
        let isolated = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact"])
            .arg("child::isolation::tests::stands_in_for_a_hijacked_script")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&isolated.stdout);
        assert!(isolated.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
    }
}
