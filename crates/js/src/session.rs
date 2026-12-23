use std::{cell::Cell, sync::Arc, time::Duration};

use tokio::{
    runtime::Handle,
    select,
    sync::{SetOnce, mpsc::WeakSender},
    time::{Instant, sleep},
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::ScriptError,
    host::{HostCall, HostError, HostObject, Reply},
    host_objects::HostObjects,
    limits::{ARGUMENT_LIMIT_BYTES, MEMORY_LIMIT_BYTES, OUTPUT_LIMIT_BYTES},
    run::ScriptEvent,
};

/// What a script's thread and its supervisor share: the reasons to end the script, and what
/// has to be let go of when it ends.
#[derive(Clone)]
pub(crate) struct Watch {
    pub cancel: CancellationToken,
    pub started: Instant,
    pub time_limit: Duration,
    /// Weak, so that a thread stuck in a long built-in cannot keep the stream open.
    pub events: WeakSender<ScriptEvent>,
    pub stopped: Arc<SetOnce<ScriptError>>,
    pub objects: Arc<HostObjects>,
}

impl Watch {
    /// The first reason wins, and every later check fails.
    pub fn stop(&self, reason: ScriptError) -> Stopped {
        // An error only says that there already is a reason
        drop(self.stopped.set(reason));
        Stopped
    }

    fn reason_to_stop(&self) -> Option<ScriptError> {
        let unread = || {
            self.events
                .upgrade()
                .is_none_or(|events| events.is_closed())
        };
        if self.cancel.is_cancelled() || unread() {
            return Some(ScriptError::Cancelled);
        }
        (self.started.elapsed() >= self.time_limit)
            .then_some(ScriptError::TimedOut(self.time_limit))
    }

    /// For a reason from outside the script.
    async fn until_ended(&self) -> ScriptError {
        let Some(events) = self.events.upgrade() else {
            return ScriptError::Cancelled;
        };
        select! {
            () = self.cancel.cancelled() => ScriptError::Cancelled,
            () = events.closed() => ScriptError::Cancelled,
            () = sleep(self.time_limit.saturating_sub(self.started.elapsed())) => {
                ScriptError::TimedOut(self.time_limit)
            }
        }
    }

    pub async fn until_stopped(&self) -> ScriptError {
        select! {
            biased;
            reason = self.stopped.wait() => reason.clone(),
            reason = self.until_ended() => {
                self.stop(reason);
                self.stopped.wait().await.clone()
            }
        }
    }
}

/// The script has to end. [`Watch::stopped`] holds the reason.
#[derive(Debug)]
pub(crate) struct Stopped;

pub(crate) enum CallError {
    Stopped,
    Thrown(String),
}

impl From<Stopped> for CallError {
    fn from(Stopped: Stopped) -> Self {
        Self::Stopped
    }
}

/// One run's link to the outside: its events, its host calls and the reason it must end.
pub(crate) struct Session {
    watch: Watch,
    runtime: Handle,
    output_left: Cell<usize>,
    arguments_left: Cell<usize>,
    held: Cell<usize>,
}

impl Session {
    pub fn new(watch: Watch, runtime: Handle) -> Self {
        Self {
            watch,
            runtime,
            output_left: Cell::new(OUTPUT_LIMIT_BYTES),
            arguments_left: Cell::new(ARGUMENT_LIMIT_BYTES),
            held: Cell::new(0),
        }
    }

    pub fn stop(&self, reason: ScriptError) -> Stopped {
        self.watch.stop(reason)
    }

    pub fn objects(&self) -> &Arc<HostObjects> {
        &self.watch.objects
    }

    pub fn check(&self) -> Result<(), Stopped> {
        if self.watch.stopped.get().is_some() {
            return Err(Stopped);
        }
        self.watch
            .reason_to_stop()
            .map_or(Ok(()), |reason| Err(self.stop(reason)))
    }

    pub fn outcome(&self, result: Result<(), ScriptError>) -> Result<(), ScriptError> {
        self.watch.stopped.get().cloned().map_or(result, Err)
    }

    /// Counts memory a script keeps in use outside QuickJS, which QuickJS's own limit misses.
    pub fn hold(&self, bytes: usize) -> Result<(), Stopped> {
        let held = self.held.get() + bytes;
        if held > MEMORY_LIMIT_BYTES {
            return Err(self.stop(ScriptError::OutOfMemory));
        }
        self.held.set(held);
        Ok(())
    }

    pub fn release(&self, bytes: usize) {
        self.held.set(self.held.get() - bytes);
    }

    pub fn output_left(&self) -> usize {
        self.output_left.get()
    }

    /// Runs `call`, and gives back what it took of the argument limit once it is over.
    pub fn with_arguments<T>(&self, call: impl FnOnce() -> T) -> T {
        let before = self.arguments_left.get();
        let result = call();
        self.arguments_left.set(before);
        result
    }

    /// `None` when there is not enough left.
    pub fn take_arguments(&self, bytes: usize) -> Option<()> {
        let left = self.arguments_left.get().checked_sub(bytes)?;
        self.arguments_left.set(left);
        Some(())
    }

    pub fn emit(&self, event: ScriptEvent) -> Result<(), Stopped> {
        let left = self.output_left.get().checked_sub(event.size());
        let Some(left) = left else {
            return Err(self.stop(ScriptError::TooMuchOutput));
        };
        self.output_left.set(left);
        let Some(events) = self.watch.events.upgrade() else {
            return Err(self.stop(ScriptError::Cancelled));
        };
        self.wait_for(events.send(event))?
            .map_err(|_unsent| self.stop(ScriptError::Cancelled))
    }

    pub fn call(&self, object: &dyn HostObject, call: HostCall) -> Result<Reply, CallError> {
        self.wait_for(object.call(call))?
            .map_err(|error| match error {
                HostError::Throw(message) => CallError::Thrown(message),
                HostError::Stop(reason) => self.stop(ScriptError::StoppedByHost(reason)).into(),
            })
    }

    fn wait_for<F: Future>(&self, future: F) -> Result<F::Output, Stopped> {
        self.check()?;
        self.runtime.block_on(async {
            select! {
                biased;
                _reason = self.watch.until_stopped() => Err(Stopped),
                output = future => Ok(output),
            }
        })
    }
}
