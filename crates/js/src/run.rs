use std::time::Duration;

use datawicket_core::value::Value;
use tokio::{
    join, select,
    sync::{
        Semaphore,
        mpsc::{self, Sender},
    },
    time::{Instant, sleep},
};
use tokio_util::sync::CancellationToken;

use crate::{
    conversation::Conversation,
    error::{ScriptError, StartError},
    host::Global,
    limits::{EVENT_BUFFER, LIVE_SCRIPT_LIMIT, LONGEST_START, SOURCE_LIMIT_BYTES},
    program::{InstalledProgram, ScriptProgram, installed_program},
};

static SLOTS: Semaphore = Semaphore::const_new(LIVE_SCRIPT_LIMIT);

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
    /// last expression comes last, also when it is only the name of a variable. What is
    /// `undefined` is left out. Anything that is
    /// not data, such as a function, is a [`Value::Tagged`] whose two fields both say what
    /// it is.
    Result {
        label: String,
        value: Value,
    },
    /// The next items of the list in the last result.
    MoreItems(Vec<Value>),
    /// Always the last event.
    Finished(Result<(), ScriptError>),
}

impl ScriptEvent {
    pub(crate) fn size(&self) -> usize {
        let content = match self {
            Self::Print(text) => text.len(),
            Self::Result { label, value } => label.len() + value.size(),
            Self::MoreItems(items) => items.iter().map(Value::size).sum(),
            Self::Finished(_) => 0,
        };
        size_of::<Self>() + content
    }
}

/// Runs a script in a program of its own. Dropping the receiver cancels it.
///
/// The program is killed when the script ends in any way, and is normally gone before the last
/// event is sent. So are the host objects, except one whose call blocks its thread.
///
/// # Panics
///
/// Outside a Tokio runtime with time and I/O enabled.
pub fn run(request: ScriptRequest) -> mpsc::Receiver<ScriptEvent> {
    run_in(installed_program(), request)
}

pub(crate) fn run_in(
    program: Result<InstalledProgram, StartError>,
    request: ScriptRequest,
) -> mpsc::Receiver<ScriptEvent> {
    let (events, receiver) = mpsc::channel(EVENT_BUFFER);
    tokio::spawn(async move {
        // Reserved first, so a full channel cannot hold back the last event
        let Ok(last_event) = events.clone().reserve_owned().await else {
            return;
        };
        let outcome = conduct(program, request, &events).await;
        last_event.send(ScriptEvent::Finished(outcome));
    });
    receiver
}

async fn conduct(
    program: Result<InstalledProgram, StartError>,
    request: ScriptRequest,
    events: &Sender<ScriptEvent>,
) -> Result<(), ScriptError> {
    if request.source.len() > SOURCE_LIMIT_BYTES {
        return Err(ScriptError::SourceTooLong);
    }
    let Ok(slot) = SLOTS.try_acquire() else {
        return Err(ScriptError::TooManyScripts);
    };
    let out_of_time = sleep(request.time_limit);
    let start_by = Instant::now() + LONGEST_START;
    let InstalledProgram { path, sandbox } = program?;
    let (mut program, socket) = ScriptProgram::start(&path)?;
    let mut conversation = Conversation::over(socket, &request.source, events);
    let ended = async {
        conversation.expect_greeting(sandbox, start_by).await?;
        conversation.hold(request.globals).await
    };
    let outcome = select! {
        biased;
        () = request.cancel.cancelled() => Err(ScriptError::Cancelled),
        () = events.closed() => Err(ScriptError::Cancelled),
        () = out_of_time => Err(ScriptError::TimedOut(request.time_limit)),
        outcome = ended => outcome,
        () = program.until_long_gone() => Err(ScriptError::EngineFailed),
    };
    join!(program.end(slot), conversation.end());
    outcome
}
