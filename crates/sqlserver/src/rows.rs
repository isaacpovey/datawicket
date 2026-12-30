use datawicket_core::{engine::Limits, value::Value};
use mssql_tds::error::Error;

use crate::connection::Client;
use datawicket_core::outbox::row_bytes;

const CHUNK_ROWS: usize = 500;
/// Wide rows are passed on before a batch is full, to bound what waits in the event channel.
const CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Budget {
    rows_left: u64,
    bytes_left: Option<u64>,
    pub returned: u64,
    pub truncated: bool,
}

impl Budget {
    pub(crate) fn new(limits: &Limits) -> Self {
        Self {
            rows_left: limits.rows.get(),
            bytes_left: limits.bytes.map(Into::into),
            returned: 0,
            truncated: false,
        }
    }

    fn spend(self, bytes: u64) -> Option<Self> {
        let bytes_left = match self.bytes_left {
            Some(left) => Some(left.checked_sub(bytes)?),
            None => None,
        };
        Some(Self {
            rows_left: self.rows_left.checked_sub(1)?,
            bytes_left,
            returned: self.returned + 1,
            ..self
        })
    }

    fn exhausted(self) -> Self {
        Self {
            rows_left: 0,
            truncated: true,
            ..self
        }
    }
}

pub(crate) struct Chunk {
    pub rows: Vec<Vec<Value>>,
    pub budget: Budget,
    pub is_last: bool,
}

/// The next rows of the current result. Reads one row more than may be returned, to learn
/// whether there are more.
pub(crate) async fn next_chunk(client: &mut Client, budget: Budget) -> Result<Chunk, Error> {
    let mut chunk = Chunk {
        rows: vec![],
        budget,
        is_last: false,
    };
    let mut bytes = 0;
    while bytes < CHUNK_BYTES && chunk.rows.len() < CHUNK_ROWS && !chunk.budget.truncated {
        let Some(row) = client.next_row().await? else {
            chunk.is_last = true;
            break;
        };
        let size = row_bytes(&row.0);
        let sent: usize = row.0.iter().map(content_bytes).sum();
        match chunk.budget.spend(u64::try_from(sent).unwrap_or(u64::MAX)) {
            Some(budget) => {
                chunk.budget = budget;
                bytes += size;
                chunk.rows.push(row.0);
            }
            None => chunk.budget = chunk.budget.exhausted(),
        }
    }
    Ok(chunk)
}

/// Without what every value takes in memory.
fn content_bytes(value: &Value) -> usize {
    let at_least = match value {
        Value::Null => 0,
        Value::Int64(_) | Value::Double(_) | Value::Time(_) | Value::Timestamp(_) => 8,
        Value::Uuid(_) | Value::TimestampTz(_) | Value::ObjectId(_) => 16,
        Value::Bool(_)
        | Value::Int32(_)
        | Value::Date(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Json(_)
        | Value::Bytes(_)
        | Value::Array(_)
        | Value::Document(_)
        | Value::Tagged { .. } => 4,
    };
    (value.size() - size_of::<Value>()).max(at_least)
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU64, time::Duration};

    use super::*;

    fn budget(rows: u64, bytes: Option<u64>) -> Budget {
        Budget::new(&Limits {
            rows: NonZeroU64::new(rows).unwrap(),
            bytes: bytes.map(|bytes| NonZeroU64::new(bytes).unwrap()),
            time: Duration::from_secs(1),
        })
    }

    #[test]
    fn a_row_must_fit_both_limits() {
        let one_row = budget(1, None).spend(1_000).unwrap();
        assert_eq!(one_row.returned, 1);
        assert_eq!(one_row.spend(0), None);
        let ten_bytes = budget(5, Some(10)).spend(10).unwrap();
        assert_eq!(ten_bytes.spend(1), None);
        assert_eq!(budget(5, Some(10)).spend(11), None);
    }

    #[test]
    fn a_value_of_fixed_length_counts_whole() {
        for (value, bytes) in [
            (Value::Null, 0),
            (Value::Int32(1), 4),
            (Value::Int64(1), 8),
            (Value::Uuid(uuid::Uuid::nil()), 16),
            (Value::Text("a".repeat(9)), 9),
        ] {
            assert_eq!(content_bytes(&value), bytes, "{value:?}");
        }
    }

    #[test]
    fn nothing_fits_once_a_row_was_left_out() {
        let budget = budget(5, Some(10)).exhausted();
        assert!(budget.truncated);
        assert_eq!(budget.spend(1), None);
    }
}
