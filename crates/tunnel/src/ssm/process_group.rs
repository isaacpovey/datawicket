use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    process::Stdio,
    sync::{Mutex, PoisonError},
};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use tokio::{
    process::{Child, ChildStderr, Command},
    signal::unix::{SignalKind, signal},
};

/// Not the inherited `PATH`, which could name another program `lsof`.
const SYSTEM_FOLDERS: &str = "/usr/sbin:/usr/bin";

/// macOS takes two steps to open a socket that new processes do not inherit.
/// A process started in between would keep the port of `free_address`.
static STARTING: Mutex<()> = Mutex::new(());

/// The plugin cannot pick a port and tell us, so another program could take
/// this one first. `ProcessGroup::listens_on` catches that.
pub fn free_address() -> io::Result<SocketAddr> {
    let _nothing_starts = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()
}

fn start(command: &mut Command) -> io::Result<Child> {
    let _no_new_sockets = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    command.kill_on_drop(true).spawn()
}

/// A program and everything it started. All of it is killed on drop.
pub struct ProcessGroup {
    _leader: Child,
    id: Pid,
}

impl ProcessGroup {
    /// `command` must pipe its error output.
    pub fn spawn(mut command: Command) -> io::Result<(Self, ChildStderr)> {
        let mut leader = start(command.process_group(0))?;
        let id = leader
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or(io::ErrorKind::NotFound)?;
        let stderr = leader.stderr.take();
        let group = Self {
            _leader: leader,
            id,
        };
        Ok((group, stderr.ok_or(io::ErrorKind::BrokenPipe)?))
    }

    /// Waits for the leader without collecting it. Until it is collected the
    /// system cannot give its id to another process, so `drop` cannot hit a stranger.
    pub async fn exited(&self) -> io::Result<()> {
        let mut child_changes = signal(SignalKind::child())?;
        let without_collecting =
            WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        while waitid(WaitId::Pid(self.id), without_collecting)?.is_none() {
            child_changes.recv().await;
        }
        Ok(())
    }

    pub async fn listens_on(&self, address: SocketAddr) -> io::Result<bool> {
        let mut lsof = Command::new("lsof");
        lsof.env("PATH", SYSTEM_FOLDERS)
            .args(["-nPw", "-a", "-sTCP:LISTEN"])
            .arg(format!("-g{}", self.id))
            .arg(format!("-iTCP@{address}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match start(&mut lsof)?.wait().await?.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            Some(_) | None => Err(io::Error::other("lsof did not finish")),
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // Fails only when every process in the group is already gone.
        kill_process_group(self.id, Signal::KILL).ok();
    }
}
