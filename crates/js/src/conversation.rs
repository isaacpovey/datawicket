use std::{ops::Range, sync::Arc};

use datawicket_core::value::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc::Sender,
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};

use crate::{
    error::{ScriptError, StartError},
    host::{Global, HostCall, HostError, HostObject, Reply},
    limits::{
        ARGUMENT_LIMIT_BYTES, BUILD, EVENT_BUFFER, KILL_GRACE, LONGEST_MESSAGE,
        MESSAGE_LIMIT_BYTES, MESSAGE_LIMIT_CHARS, OUTPUT_LIMIT_BYTES, VALUE_DEPTH_LIMIT,
    },
    objects::HostObjects,
    position::Position,
    program::SandboxNeed,
    run::ScriptEvent,
    show::{cut_below, label, shorten},
    unfit::Unfit,
    wire::{
        Broken, Failure, FromChild, Handle, LENGTH_BYTES, Question, Room, Sandbox, SentGlobal,
        SentReply, ToChild, decode, frame,
    },
};

/// The app's side of a script that runs in its own program.
///
/// It takes one message at a time and carries it out before it reads the next. So a refusal is
/// final whatever the program sends after it.
pub(crate) struct Conversation<'a> {
    source: &'a str,
    events: &'a Sender<ScriptEvent>,
    messages: BufReader<OwnedReadHalf>,
    answers: OwnedWriteHalf,
    objects: HostObjects,
    /// At most one, since the next message waits for it.
    calls: JoinSet<Result<Reply, HostError>>,
    output_left: usize,
}

impl From<Broken> for ScriptError {
    fn from(Broken: Broken) -> Self {
        Self::EngineFailed
    }
}

impl<'a> Conversation<'a> {
    pub fn over(socket: UnixStream, source: &'a str, events: &'a Sender<ScriptEvent>) -> Self {
        let (messages, answers) = socket.into_split();
        Self {
            source,
            events,
            messages: BufReader::new(messages),
            answers,
            objects: HostObjects::default(),
            calls: JoinSet::new(),
            output_left: OUTPUT_LIMIT_BYTES,
        }
    }

    pub async fn hold(&mut self, globals: Vec<Global>) -> Result<(), ScriptError> {
        let globals: Result<_, ScriptError> = globals
            .into_iter()
            .map(|global| {
                Ok(match global {
                    Global::Object { name, object } => SentGlobal::Object {
                        name,
                        object: self.objects.give(object)?,
                    },
                    Global::Functions(object) => SentGlobal::Functions(self.objects.give(object)?),
                })
            })
            .collect();
        let source = self.source.to_owned();
        let globals = globals?;
        self.send(&ToChild::Start { source, globals }).await?;
        loop {
            match self.next_message().await? {
                FromChild::Hello { .. } => return Err(Broken.into()),
                FromChild::Call { object, question } => {
                    let answer = self.call(object, question).await?;
                    self.send(&ToChild::Answer(answer)).await?;
                }
                FromChild::Release(object) => self.objects.take_back(object)?,
                FromChild::Print(text) => self.emit(ScriptEvent::Print(text)).await?,
                FromChild::Result { label, value } => {
                    let label = self.label(label)?;
                    self.emit(ScriptEvent::Result { label, value }).await?;
                }
                FromChild::HostResult { label, object } => {
                    let answer = self.show_object(label, object).await?;
                    self.send(&ToChild::Answer(answer)).await?;
                }
                FromChild::Finished(outcome) => {
                    return outcome.map_err(|failure| self.explain(failure));
                }
            }
        }
    }

    /// Comes before [`Self::hold`]. None of the script has run yet, so what the program says of
    /// itself can be trusted.
    pub async fn expect_greeting(
        &mut self,
        need: SandboxNeed,
        start_by: Instant,
    ) -> Result<(), StartError> {
        let greeting = timeout_at(start_by, self.next_message()).await;
        let Ok(Ok(FromChild::Hello { build, sandbox })) = greeting else {
            return Err(StartError::Failed);
        };
        if build != BUILD {
            return Err(StartError::OtherVersion);
        }
        match (need, sandbox) {
            (SandboxNeed::Required, Sandbox::Off) => Err(StartError::NotSandboxed),
            (SandboxNeed::Required, Sandbox::On) | (SandboxNeed::Optional, _) => Ok(()),
        }
    }

    /// Waits as long as the script computes, but not for the rest of a message.
    async fn next_message(&mut self) -> Result<FromChild, Broken> {
        let begun = self.messages.fill_buf().await.or(Err(Broken))?;
        if begun.is_empty() {
            return Err(Broken);
        }
        let content = timeout(LONGEST_MESSAGE, self.read_message()).await;
        let room = Room {
            bytes: ARGUMENT_LIMIT_BYTES,
            levels: VALUE_DEPTH_LIMIT,
        };
        decode(&content.or(Err(Broken))??, room)
    }

    async fn read_message(&mut self) -> Result<Vec<u8>, Broken> {
        let mut length = [0; LENGTH_BYTES];
        let messages = &mut self.messages;
        messages.read_exact(&mut length).await.or(Err(Broken))?;
        let length = usize::from_le_bytes(length);
        if length > MESSAGE_LIMIT_BYTES {
            return Err(Broken);
        }
        let expected = u64::try_from(length).or(Err(Broken))?;
        // Grows with what arrives, and not with what was announced
        let mut content = Vec::new();
        let mut rest = messages.take(expected);
        rest.read_to_end(&mut content).await.or(Err(Broken))?;
        (content.len() == length).then_some(content).ok_or(Broken)
    }

    async fn send(&mut self, message: &ToChild) -> Result<(), Broken> {
        self.answers
            .write_all(&frame(message))
            .await
            .or(Err(Broken))
    }

    async fn call(
        &mut self,
        object: Handle,
        question: Question,
    ) -> Result<Result<SentReply, String>, ScriptError> {
        let (object, call) = self.objects.check(object, question)?;
        Ok(Ok(match self.ask(object, call).await? {
            Ok(Reply::Value(value)) => SentReply::Value(value),
            Ok(Reply::Object(object)) => SentReply::Object(self.objects.give(object)?),
            Ok(Reply::Undefined) => SentReply::Undefined,
            Ok(Reply::Part(_)) => return Err(ScriptError::EngineFailed),
            Err(message) => return Ok(Err(message)),
        }))
    }

    /// Runs the call in a task of its own, because one that blocks its thread must not hold back
    /// the time limit. The inner error is for the script, the outer one ends it.
    async fn ask(
        &mut self,
        object: Arc<dyn HostObject>,
        call: HostCall,
    ) -> Result<Result<Reply, String>, ScriptError> {
        self.calls.spawn(async move { object.call(call).await });
        match self.calls.join_next().await {
            Some(Ok(Ok(reply))) => Ok(Ok(reply)),
            Some(Ok(Err(HostError::Throw(message)))) => Ok(Err(message)),
            Some(Ok(Err(HostError::Stop(reason)))) => Err(ScriptError::StoppedByHost(reason)),
            // It panicked
            Some(Err(_)) | None => Err(ScriptError::EngineFailed),
        }
    }

    /// Gives up a call in progress, and waits a moment until it let go of its object.
    pub async fn end(mut self) {
        drop(timeout(KILL_GRACE, self.calls.shutdown()).await);
    }

    /// Shows what a host object left at the end of a script stands for, such as the rows of a
    /// query. They do not pass through the script's program.
    async fn show_object(
        &mut self,
        range: Range<usize>,
        object: Handle,
    ) -> Result<Result<SentReply, String>, ScriptError> {
        let label = self.label(range)?;
        let object = self.objects.get(object)?;
        let method = object.class().result.ok_or(Broken)?;
        let value = match self.next_result(&object, method).await? {
            Ok(Reply::Part(first)) => {
                return self.show_parts((label, first), (object, method)).await;
            }
            Ok(Reply::Value(value)) => cut_below(value, VALUE_DEPTH_LIMIT),
            Ok(Reply::Object(object)) => Unfit::HostObject(object.class().name).into_shown(),
            Ok(Reply::Undefined) => Unfit::Undefined.into_shown(),
            Err(message) => return Ok(Err(message)),
        };
        self.emit(ScriptEvent::Result { label, value }).await?;
        Ok(Ok(SentReply::Undefined))
    }

    async fn next_result(
        &mut self,
        object: &Arc<dyn HostObject>,
        method: &'static str,
    ) -> Result<Result<Reply, String>, ScriptError> {
        let call = HostCall {
            method,
            arguments: Vec::new(),
        };
        self.ask(Arc::clone(object), call).await
    }

    async fn show_parts(
        &mut self,
        (label, first): (String, Vec<Value>),
        (object, method): (Arc<dyn HostObject>, &'static str),
    ) -> Result<Result<SentReply, String>, ScriptError> {
        let shown = |items: Vec<Value>| {
            let items = items.into_iter();
            items
                .map(|item| cut_below(item, VALUE_DEPTH_LIMIT - 1))
                .collect()
        };
        let value = Value::Array(shown(first));
        self.emit_alone(ScriptEvent::Result { label, value })
            .await?;
        loop {
            match self.next_result(&object, method).await? {
                Ok(Reply::Part(items)) => {
                    self.emit_alone(ScriptEvent::MoreItems(shown(items)))
                        .await?;
                }
                Ok(Reply::Undefined) => return Ok(Ok(SentReply::Undefined)),
                Ok(Reply::Value(_) | Reply::Object(_)) => return Err(ScriptError::EngineFailed),
                Err(message) => return Ok(Err(message)),
            }
        }
    }

    /// Waits until the reader has taken every event before it, so it does not count towards the
    /// limit on what can pile up.
    async fn emit_alone(&self, event: ScriptEvent) -> Result<(), ScriptError> {
        let every_place = self.events.reserve_many(EVENT_BUFFER - 1).await;
        let mut places = every_place.or(Err(ScriptError::Cancelled))?;
        if let Some(place) = places.next() {
            place.send(event);
        }
        Ok(())
    }

    fn label(&self, range: Range<usize>) -> Result<String, Broken> {
        self.source.get(range).map(label).ok_or(Broken)
    }

    async fn emit(&mut self, event: ScriptEvent) -> Result<(), ScriptError> {
        let left = self.output_left.checked_sub(event.size());
        self.output_left = left.ok_or(ScriptError::TooMuchOutput)?;
        let sent = self.events.send(event).await;
        sent.or(Err(ScriptError::Cancelled))
    }

    fn explain(&self, failure: Failure) -> ScriptError {
        match failure {
            Failure::Thrown { message, offset } => ScriptError::Thrown {
                message: shorten(&message, MESSAGE_LIMIT_CHARS),
                position: offset.and_then(|offset| Position::at(self.source, offset)),
            },
            Failure::NeverSettles => ScriptError::NeverSettles,
            Failure::OutOfMemory => ScriptError::OutOfMemory,
            Failure::TooMuchOutput => ScriptError::TooMuchOutput,
            Failure::EngineFailed => ScriptError::EngineFailed,
        }
    }
}
