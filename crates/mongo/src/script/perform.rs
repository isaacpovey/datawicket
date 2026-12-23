use std::sync::Arc;

use datawicket_core::{engine::EngineError, value::Value};
use datawicket_js::{HostError, Reply};
use mongodb::bson::{RawBsonRef, RawDocument, RawDocumentBuf};
use tokio::time::Instant;

use super::run::{Admitted, OnError, Request, Run, stop};
use crate::{error::malformed_answer, value::to_value};

/// What the replies to one operation come down to.
pub(super) struct Answer {
    /// `None` when there is nothing, which a script sees as `null`.
    pub value: Option<Value>,
    pub affected: Option<u64>,
    /// The server's own words about a write that it did not do, or not in full.
    pub failure: Option<String>,
}

impl Answer {
    pub(super) fn plain(value: Value) -> Self {
        Self {
            value: Some(value),
            affected: None,
            failure: None,
        }
    }

    /// `value`, unless the server says that something went wrong.
    pub(super) fn done(value: Value) -> impl FnOnce(&RawDocument) -> Result<Self, HostError> {
        |reply| {
            Ok(Self {
                failure: write_error(reply),
                ..Self::plain(value)
            })
        }
    }
}

struct Replies {
    index: usize,
    received: Vec<RawDocumentBuf>,
    /// Why the commands after these were not sent, or got no reply.
    failure: Option<HostError>,
}

impl Run {
    /// Sends an operation whose commands each get one reply.
    pub(super) async fn perform(
        self: &Arc<Self>,
        request: Request,
        read: impl FnOnce(&[RawDocumentBuf]) -> Result<Answer, HostError> + Send + 'static,
    ) -> Result<Reply, HostError> {
        let admitted = self.admit(request).await?;
        let run = Arc::clone(self);
        let performed = self.sent.spawn(async move {
            let replies = run.replies(admitted).await;
            run.conclude(replies, read).await
        });
        let value = performed.await.unwrap_or(Err(stop(EngineError::Lost)))?;
        Ok(Reply::Value(value.unwrap_or(Value::Null)))
    }

    /// For an operation that is one command.
    pub(super) async fn ask(
        self: &Arc<Self>,
        request: Request,
        read: impl FnOnce(&RawDocument) -> Result<Answer, HostError> + Send + 'static,
    ) -> Result<Reply, HostError> {
        let answer = self.perform(request, |replies| match replies {
            [reply] => read(reply),
            _ => Err(stop(malformed_answer())),
        });
        answer.await
    }

    async fn replies(&self, admitted: Admitted) -> Replies {
        let started = Instant::now();
        let mut replies = Replies {
            index: admitted.index,
            received: vec![],
            failure: None,
        };
        for command in admitted.commands {
            // Closed once the script has to end
            if self.sent.is_closed() {
                replies.failure = Some(stop(EngineError::Cancelled));
                break;
            }
            let reply = match self.send(&admitted.route, command).await {
                Ok(reply) => reply,
                Err(error) => {
                    replies.failure = Some(error);
                    break;
                }
            };
            let is_failed = write_error(&reply).is_some();
            replies.received.push(reply);
            if is_failed && admitted.on_error == OnError::Stop {
                break;
            }
        }
        self.operations.took(admitted.index, started.elapsed());
        replies
    }

    /// Tells about the operation, unless nothing came of it.
    async fn conclude(
        &self,
        replies: Replies,
        read: impl FnOnce(&[RawDocumentBuf]) -> Result<Answer, HostError>,
    ) -> Result<Option<Value>, HostError> {
        let index = replies.index;
        let answer = match (replies.received.as_slice(), replies.failure) {
            ([], failure) => {
                self.operations.failed(index);
                return Err(failure.unwrap_or_else(|| stop(malformed_answer())));
            }
            (received, failure) => read(received).map(|answer| (answer, failure)),
        };
        let (answer, failure) = answer.inspect_err(|_| self.operations.failed(index))?;
        let failure = failure.or(answer.failure.map(HostError::Throw));
        if failure.is_some() && answer.affected.unwrap_or(0) == 0 {
            self.operations.failed(index);
        }
        if let (Some(value), None) = (&answer.value, &failure) {
            let values = if let Value::Array(items) = value {
                items.as_slice()
            } else {
                std::slice::from_ref(value)
            };
            for value in values {
                self.operations.returned(index, value);
            }
        }
        self.operations.affected(index, answer.affected);
        self.operations.done(index).await;
        failure.map_or(Ok(answer.value), Err)
    }
}

/// What the server says about the first write that failed, or about one that it cannot be sure of.
pub(super) fn write_error(reply: &RawDocument) -> Option<String> {
    let first = reply
        .get_array("writeErrors")
        .ok()
        .and_then(|errors| errors.into_iter().next()?.ok()?.as_document());
    let error = first.or_else(|| reply.get_document("writeConcernError").ok())?;
    let message = error
        .get_str("errmsg")
        .unwrap_or("the server refused the write");
    Some(message.to_owned())
}

pub(super) fn count(reply: &RawDocument, field: &str) -> u64 {
    let number = reply.get(field).ok().flatten();
    let whole = number.and_then(|number| {
        let long = number.as_i64().or(number.as_i32().map(i64::from));
        long.and_then(|number| u64::try_from(number).ok())
    });
    whole.unwrap_or(0)
}

pub(super) fn script_value(bson: RawBsonRef<'_>) -> Result<Value, HostError> {
    to_value(bson).map_err(|error| HostError::Throw(error.to_string()))
}
