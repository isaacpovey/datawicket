//! The connection to one agent, which may be slow, silent or hostile. rmcp puts no limit on how
//! long it waits for one, nor on how much it keeps of what it was sent and has to send.

use std::{future::pending, io, iter, sync::Arc, time::Duration};

use rmcp::{
    ErrorData, RoleServer,
    model::{
        ClientNotification, ClientRequest, GetMeta, JsonRpcMessage, NumberOrString, ProgressToken,
    },
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{Transport, async_rw::AsyncRwTransport},
};
use serde::Serialize;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf, split},
    sync::Semaphore,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use super::incoming::{Incoming, WHOLE_MESSAGE_WITHIN};

/// Clients count, or use a UUID.
const LONGEST_ID: usize = 256;
/// Clients say their name and list a few abilities, in less than 1 KB.
const LONGEST_HELLO: usize = 64 * 1024;
const LONGEST_ERROR: usize = 1024;
const TAKES_AN_ANSWER_WITHIN: Duration = Duration::from_secs(30);
const MOST_UNSENT: usize = 32;

#[derive(Debug, Clone, Default)]
pub(super) struct HangUp {
    /// Cancelled as soon as the agent is gone too.
    pub now: CancellationToken,
    /// For an agent that has to hear why first.
    pub after_an_answer: CancellationToken,
}

pub(super) struct AgentTransport<S: AsyncRead + AsyncWrite> {
    messages: AsyncRwTransport<RoleServer, Incoming<ReadHalf<S>>, WriteHalf<S>>,
    /// `None` once there was a message. A line that is not one does not count.
    first_message_by: Option<Instant>,
    unsent: Arc<Semaphore>,
    hang_up: HangUp,
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> AgentTransport<S> {
    pub(super) fn new((stream, hang_up): (S, HangUp)) -> Self {
        let (read, write) = split(stream);
        Self {
            messages: AsyncRwTransport::new_server(Incoming::from(read), write),
            first_message_by: Some(Instant::now() + WHOLE_MESSAGE_WITHIN),
            unsent: Arc::new(Semaphore::new(MOST_UNSENT)),
            hang_up,
        }
    }

    async fn next(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        let too_late = async {
            match self.first_message_by {
                Some(end) => sleep_until(end).await,
                None => pending().await,
            }
        };
        let next = tokio::select! {
            biased;
            () = self.hang_up.now.cancelled() => None,
            () = too_late => None,
            next = self.messages.receive() => next,
        };
        self.first_message_by = None;
        next.filter(|message| !has_a_long_id(message) && !is_a_long_hello(message))
            .map(without_a_reason)
    }
}

/// rmcp keeps it for as long as the agent is connected.
fn is_a_long_hello(message: &RxJsonRpcMessage<RoleServer>) -> bool {
    let JsonRpcMessage::Request(asked) = message else {
        return false;
    };
    let ClientRequest::InitializeRequest(hello) = &asked.request else {
        return false;
    };
    is_longer_than((LONGEST_HELLO, &hello.params))
}

fn is_longer_than((most, what): (usize, &impl Serialize)) -> bool {
    serde_json::to_vec(what).map_or(true, |json| json.len() > most)
}

/// rmcp repeats what it did not understand, which can be megabytes long.
fn without_a_long_error(mut message: TxJsonRpcMessage<RoleServer>) -> TxJsonRpcMessage<RoleServer> {
    if let JsonRpcMessage::Error(answer) = &mut message
        && is_longer_than((LONGEST_ERROR, &answer.error))
    {
        let words = "The request is wrong.";
        answer.error = ErrorData::new(answer.error.code, words, None);
    }
    message
}

/// rmcp keeps the ids and the progress tokens of the last 1,024 requests that were taken back.
fn has_a_long_id(message: &RxJsonRpcMessage<RoleServer>) -> bool {
    let JsonRpcMessage::Request(asked) = message else {
        return false;
    };
    let token = asked.request.get_meta().get_progress_token();
    let token = token.map(|ProgressToken(token)| token);
    let ids = iter::once(&asked.id).chain(&token);
    ids.into_iter().any(|id| match id {
        NumberOrString::Number(_) => false,
        NumberOrString::String(id) => id.len() > LONGEST_ID,
    })
}

/// It keeps why they were taken back too, and nobody reads that.
fn without_a_reason(mut message: RxJsonRpcMessage<RoleServer>) -> RxJsonRpcMessage<RoleServer> {
    if let JsonRpcMessage::Notification(told) = &mut message
        && let ClientNotification::CancelledNotification(cancelled) = &mut told.notification
    {
        cancelled.params.reason = None;
    }
    message
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> Transport<RoleServer> for AgentTransport<S> {
    type Error = io::Error;

    fn send(
        &mut self,
        message: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let slot = Arc::clone(&self.unsent).try_acquire_owned();
        let sending = self.messages.send(without_a_long_error(message));
        let hang_up = self.hang_up.clone();
        async move {
            let sent = async {
                let _slot = slot.map_err(io::Error::other)?;
                timeout(TAKES_AN_ANSWER_WITHIN, sending).await?
            };
            tokio::select! {
                biased;
                () = hang_up.now.cancelled() => Err(io::ErrorKind::BrokenPipe.into()),
                sent = sent => {
                    if sent.is_err() || hang_up.after_an_answer.is_cancelled() {
                        hang_up.now.cancel();
                    }
                    sent
                }
            }
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        let message = self.next().await;
        if message.is_none() {
            self.hang_up.now.cancel();
        }
        message
    }

    /// Closing waits for what is still being written, which can take for ever.
    async fn close(&mut self) -> io::Result<()> {
        self.hang_up.now.cancel();
        Ok(())
    }
}
