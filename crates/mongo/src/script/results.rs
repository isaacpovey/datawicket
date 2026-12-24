use std::num::NonZeroU64;

use datawicket_core::{
    engine::{Limits, RunEvent},
    value::Value,
};

/// Keeps what a run shows within its limits. Each result may have the full number of rows, and
/// everything together the number of bytes.
pub(super) struct Results {
    rows: usize,
    room: usize,
    pub returned: u64,
    pub truncated: bool,
}

impl Results {
    pub(super) fn within(limits: Limits) -> Self {
        let size = |limit: NonZeroU64| usize::try_from(limit.get()).unwrap_or(usize::MAX);
        Self {
            rows: size(limits.rows),
            room: limits.bytes.map_or(usize::MAX, size),
            returned: 0,
            truncated: false,
        }
    }

    pub(super) fn result(&mut self, label: String, value: Value) -> Option<RunEvent> {
        let value = if let Value::Array(items) = value {
            self.first_of(items)
        } else {
            self.takes(value.size()).then_some(value)?
        };
        let result = RunEvent::Result { label, value };
        self.returned += u64::try_from(result.rows()).unwrap_or(u64::MAX);
        Some(result)
    }

    /// The cursor they come from keeps to the number of rows, and there is no limit on bytes.
    pub(super) fn more(&mut self, items: Vec<Value>) -> RunEvent {
        self.returned += u64::try_from(items.len()).unwrap_or(u64::MAX);
        RunEvent::MoreItems(items)
    }

    fn first_of(&mut self, items: Vec<Value>) -> Value {
        let most = self.rows;
        self.truncated |= items.len() > most;
        let items = items.into_iter().take(most);
        Value::Array(items.take_while(|item| self.takes(item.size())).collect())
    }

    pub(super) fn print(&mut self, text: String) -> Option<RunEvent> {
        self.takes(text.len()).then_some(RunEvent::Print(text))
    }

    /// Once something does not fit, nothing after it is shown either.
    fn takes(&mut self, bytes: usize) -> bool {
        let left = self.room.checked_sub(bytes);
        self.truncated |= left.is_none();
        self.room = left.unwrap_or(0);
        left.is_some()
    }
}
