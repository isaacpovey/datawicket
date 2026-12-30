//! How a run passes on its events without filling memory when its reader is slow.

use std::collections::VecDeque;

use crate::{engine::RunEvent, value::Value};
use tokio::sync::mpsc::{self, error::SendError};

/// Events that may wait for the reader before the server is made to wait.
const MAX_EVENTS: usize = 64;
/// How much decoded data those events may hold together. A larger event waits alone.
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// A run's side of its event channel.
pub struct Outbox {
    pub events: mpsc::Sender<RunEvent>,
    /// Of the newest events, which are the ones that may still be waiting.
    sizes: VecDeque<usize>,
}

/// `Finished` has its own place, so it arrives however full the channel is.
pub type FinishedPlace = mpsc::OwnedPermit<RunEvent>;

pub struct Channel {
    pub outbox: Outbox,
    pub finished: FinishedPlace,
    pub events: mpsc::Receiver<RunEvent>,
}

impl Channel {
    pub async fn open() -> Result<Self, SendError<()>> {
        let (sender, events) = mpsc::channel(MAX_EVENTS + 1);
        Ok(Self {
            finished: sender.clone().reserve_owned().await?,
            outbox: Outbox {
                events: sender,
                sizes: VecDeque::with_capacity(MAX_EVENTS),
            },
            events,
        })
    }
}

impl Outbox {
    /// Waits until the reader has taken enough. Fails when the reader is gone.
    pub async fn send(&mut self, event: RunEvent) -> Result<(), SendError<()>> {
        let bytes = event_bytes(&event);
        let places = MAX_EVENTS - self.events_that_may_wait_with(bytes);
        let mut permits = self.events.reserve_many(places).await?;
        permits.next().ok_or(SendError(()))?.send(event);
        drop(permits);
        if self.sizes.len() == MAX_EVENTS - 1 {
            self.sizes.pop_front();
        }
        self.sizes.push_back(bytes);
        Ok(())
    }

    fn events_that_may_wait_with(&self, bytes: usize) -> usize {
        self.sizes
            .iter()
            .rev()
            .scan(bytes, |total, size| {
                *total += size;
                Some(*total)
            })
            .take_while(|total| *total <= MAX_BYTES)
            .count()
    }
}

fn event_bytes(event: &RunEvent) -> usize {
    match event {
        RunEvent::Rows(rows) => rows.iter().map(|row| row_bytes(row)).sum(),
        RunEvent::Print(text) | RunEvent::Notice(text) => text.capacity(),
        // Only scripts leave results
        RunEvent::Started { .. }
        | RunEvent::Columns(_)
        | RunEvent::Result { .. }
        | RunEvent::MoreItems(_)
        | RunEvent::OperationDone { .. }
        | RunEvent::Finished(_) => 0,
    }
}

/// In memory, where a null costs as much as a number.
pub fn row_bytes(row: &[Value]) -> usize {
    size_of::<Vec<Value>>() + row.iter().map(value_bytes).sum::<usize>()
}

fn value_bytes(value: &Value) -> usize {
    let elsewhere = match value {
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_) => 0,
        Value::Decimal(text) | Value::Text(text) | Value::Json(text) => text.capacity(),
        Value::Bytes(bytes) => bytes.capacity(),
        Value::Array(items) => items.iter().map(value_bytes).sum(),
        Value::Document(fields) => fields
            .iter()
            .map(|(name, value)| size_of::<String>() + name.capacity() + value_bytes(value))
            .sum(),
        Value::Tagged { type_name, text } => type_name.capacity() + text.capacity(),
    };
    size_of::<Value>() + elsewhere
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(bytes: usize) -> RunEvent {
        RunEvent::Notice("x".repeat(bytes))
    }

    async fn send_until_full(outbox: &mut Outbox, bytes: usize) -> usize {
        for sent in 0.. {
            tokio::select! {
                biased;
                outcome = outbox.send(notice(bytes)) => outcome.unwrap(),
                () = tokio::task::yield_now() => return sent,
            }
        }
        unreachable!("the channel has an end")
    }

    #[tokio::test]
    async fn only_so_much_may_wait() {
        for (bytes, expected) in [
            (0, MAX_EVENTS),
            (MAX_BYTES / 4, 4),
            (3_000_000, 2),
            (2 * MAX_BYTES, 1),
        ] {
            let mut channel = Channel::open().await.unwrap();
            assert_eq!(send_until_full(&mut channel.outbox, bytes).await, expected);
            channel.events.recv().await.unwrap();
            assert_eq!(send_until_full(&mut channel.outbox, bytes).await, 1);
            channel.finished.send(notice(0));
        }
    }

    #[test]
    fn nested_values_count() {
        let null = size_of::<Value>();
        assert_eq!(value_bytes(&Value::Null), null);
        assert_eq!(value_bytes(&Value::Array(vec![Value::Null; 3])), 4 * null);
        assert_eq!(row_bytes(&[Value::Null]), size_of::<Vec<Value>>() + null);
    }
}
