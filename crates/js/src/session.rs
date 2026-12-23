use std::{
    cell::{Cell, OnceCell},
    time::Duration,
};

use tokio::{
    runtime::Handle,
    select,
    sync::mpsc::WeakSender,
    time::{Instant, sleep},
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::ScriptError,
    host::{HostCall, HostError, HostObject, Reply},
    limits::{MEMORY_LIMIT_BYTES, OUTPUT_LIMIT_BYTES},
    run::ScriptEvent,
};

/// Notices the reasons outside a script that end it.
#[derive(Clone)]
pub(crate) struct Watch {
    pub cancel: CancellationToken,
    pub started: Instant,
    pub time_limit: Duration,
    /// Weak, so that a thread stuck in a long built-in cannot keep the stream open.
    pub events: WeakSender<ScriptEvent>,
}

impl Watch {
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

    pub async fn until_stopped(&self) -> ScriptError {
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
}

/// The script has to end. [`Session::outcome`] holds the reason.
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
    stopped: OnceCell<ScriptError>,
    output_left: Cell<usize>,
    held: Cell<usize>,
}

impl Session {
    pub fn new(watch: Watch, runtime: Handle) -> Self {
        Self {
            watch,
            runtime,
            stopped: OnceCell::new(),
            output_left: Cell::new(OUTPUT_LIMIT_BYTES),
            held: Cell::new(0),
        }
    }

    /// The first reason wins, and every later check fails.
    pub fn stop(&self, reason: ScriptError) -> Stopped {
        self.stopped.get_or_init(|| reason);
        Stopped
    }

    pub fn check(&self) -> Result<(), Stopped> {
        if self.stopped.get().is_some() {
            return Err(Stopped);
        }
        self.watch
            .reason_to_stop()
            .map_or(Ok(()), |reason| Err(self.stop(reason)))
    }

    pub fn outcome(&self, result: Result<(), ScriptError>) -> Result<(), ScriptError> {
        self.stopped.get().cloned().map_or(result, Err)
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
        self.runtime
            .block_on(async {
                select! {
                    biased;
                    reason = self.watch.until_stopped() => Err(reason),
                    output = future => Ok(output),
                }
            })
            .map_err(|reason| self.stop(reason))
    }
}
