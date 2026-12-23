use std::io;

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use tokio::{
    process::{Child, ChildStderr, Command},
    signal::unix::{SignalKind, signal},
};

/// A program and everything it started. All of it is killed on drop.
pub struct ProcessGroup {
    _leader: Child,
    id: Pid,
}

impl ProcessGroup {
    /// `command` must pipe its error output.
    pub fn spawn(mut command: Command) -> io::Result<(Self, ChildStderr)> {
        let mut leader = command.process_group(0).kill_on_drop(true).spawn()?;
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
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // Fails only when every process in the group is already gone.
        kill_process_group(self.id, Signal::KILL).ok();
    }
}
