use std::{rc::Rc, sync::Arc, thread, time::Duration};

use datawicket_core::value::Value;
use tokio::{
    runtime::Handle,
    select,
    sync::{
        Semaphore, SetOnce,
        mpsc::{self, Sender},
        oneshot,
    },
    time::{Instant, sleep},
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::ScriptError,
    host::Global,
    host_objects::HostObjects,
    limits::{EVENT_BUFFER, LIVE_THREAD_LIMIT, STOP_GRACE, THREAD_STACK_BYTES},
    read::value_size,
    script::Script,
    session::{Session, Watch},
};

static FREE_THREADS: Semaphore = Semaphore::const_new(LIVE_THREAD_LIMIT);

pub struct ScriptRequest {
    pub source: String,
    pub globals: Vec<Global>,
    /// Wall clock, including host calls and time spent waiting for the reader.
    pub time_limit: Duration,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEvent {
    Print(String),
    /// What a top-level variable or the last expression holds once the script has run. The
    /// last expression comes last, and one that is `undefined` is left out. Anything that is
    /// not data, such as a function, is a [`Value::Tagged`] whose two fields both say what
    /// it is.
    Result {
        label: String,
        value: Value,
    },
    /// Always the last event.
    Finished(Result<(), ScriptError>),
}

impl ScriptEvent {
    pub(crate) fn size(&self) -> usize {
        let content = match self {
            Self::Print(text) => text.len(),
            Self::Result { label, value } => label.len() + value_size(value),
            Self::Finished(_) => 0,
        };
        size_of::<Self>() + content
    }
}

/// Runs a script on a thread of its own. Dropping the receiver cancels it.
///
/// The stream always ends within moments of a cancel or timeout. The thread normally does
/// too, but a few built-ins, such as a search through very long text, cannot be interrupted.
/// Such a thread can no longer reach the host and holds none of its objects, but it uses a
/// processor and counts as a live script until the built-in returns.
///
/// # Panics
///
/// Outside a Tokio runtime with time enabled.
pub fn run(request: ScriptRequest) -> mpsc::Receiver<ScriptEvent> {
    let (events, receiver) = mpsc::channel(EVENT_BUFFER);
    tokio::spawn(supervise(request, events));
    receiver
}

async fn supervise(request: ScriptRequest, events: Sender<ScriptEvent>) {
    // Reserved first, so a full channel cannot hold back the last event
    let Ok(last_event) = events.clone().reserve_owned().await else {
        return;
    };
    let watch = Watch {
        cancel: request.cancel,
        started: Instant::now(),
        time_limit: request.time_limit,
        events: events.downgrade(),
        stopped: Arc::new(SetOnce::new()),
        objects: Arc::new(HostObjects::new()),
    };
    let script = Script {
        source: request.source,
        globals: request.globals,
    };
    let result = select! {
        result = run_on_thread(script, watch.clone()) => result,
        reason = overdue(&watch) => Err(reason),
    };
    last_event.send(ScriptEvent::Finished(result));
}

async fn run_on_thread(script: Script, watch: Watch) -> Result<(), ScriptError> {
    let Ok(thread) = FREE_THREADS.try_acquire() else {
        return Err(ScriptError::TooManyScripts);
    };
    let runtime = Handle::current();
    let (ended, result) = oneshot::channel();
    thread::Builder::new()
        .name("script".to_owned())
        .stack_size(THREAD_STACK_BYTES)
        .spawn(move || {
            let session = Rc::new(Session::new(watch, runtime));
            let result = script.run(&session);
            drop(thread);
            // Nobody waits for the result once the grace period is over
            drop(ended.send(session.outcome(result)));
        })
        .map_err(|_io| ScriptError::EngineFailed)?;
    result
        .await
        // The thread panicked
        .unwrap_or(Err(ScriptError::EngineFailed))
}

async fn overdue(watch: &Watch) -> ScriptError {
    let reason = watch.until_stopped().await;
    sleep(STOP_GRACE).await;
    watch.objects.close();
    reason
}
