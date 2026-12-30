use std::pin::Pin;

use datawicket_core::{engine::Limits, value::Value};
use futures_util::TryStreamExt;
use tokio_postgres::{SimpleQueryMessage, SimpleQueryRow, SimpleQueryStream, types::Type};

use crate::decode::decode;
use datawicket_core::outbox::row_bytes;

const FETCH_ROWS: u64 = 500;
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

    /// One row more than may be returned, to learn whether there are more.
    pub(crate) fn fetch_size(&self) -> u64 {
        self.rows_left.saturating_add(1).min(FETCH_ROWS)
    }

    fn spend(self, sent_bytes: u64) -> Option<Self> {
        let bytes_left = match self.bytes_left {
            Some(left) => Some(left.checked_sub(sent_bytes)?),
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
    /// How many rows the whole fetch gave, once it has ended.
    pub fetched: Option<u64>,
    decoded_bytes: usize,
}

impl Chunk {
    fn add(&mut self, row: &SimpleQueryRow, types: &[Type]) -> Result<(), tokio_postgres::Error> {
        match self.budget.spend(sent_bytes(row)?) {
            Some(budget) => {
                let values = decode_row(row, types)?;
                self.budget = budget;
                self.decoded_bytes += row_bytes(&values);
                self.rows.push(values);
            }
            None => self.budget = self.budget.exhausted(),
        }
        Ok(())
    }
}

pub(crate) struct Fetch<'a> {
    pub messages: Pin<&'a mut SimpleQueryStream>,
    pub types: &'a [Type],
}

impl Fetch<'_> {
    pub(crate) async fn next_chunk(
        &mut self,
        budget: Budget,
    ) -> Result<Chunk, tokio_postgres::Error> {
        let mut chunk = Chunk {
            rows: Vec::new(),
            budget,
            fetched: None,
            decoded_bytes: 0,
        };
        while chunk.decoded_bytes < CHUNK_BYTES {
            match self.messages.try_next().await? {
                Some(SimpleQueryMessage::Row(row)) => chunk.add(&row, self.types)?,
                Some(SimpleQueryMessage::CommandComplete(count)) => chunk.fetched = Some(count),
                Some(_) => {}
                None => break,
            }
        }
        Ok(chunk)
    }
}

/// Fails when the server sends another encoding than UTF-8.
fn decode_row(row: &SimpleQueryRow, types: &[Type]) -> Result<Vec<Value>, tokio_postgres::Error> {
    types
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            let text = row.try_get(index)?;
            Ok(text.map_or(Value::Null, |text| decode(ty, text)))
        })
        .collect()
}

fn sent_bytes(row: &SimpleQueryRow) -> Result<u64, tokio_postgres::Error> {
    let bytes = (0..row.len()).try_fold(0, |bytes, index| {
        Ok(bytes + row.try_get(index)?.map_or(0, str::len))
    })?;
    Ok(u64::try_from(bytes).unwrap_or(u64::MAX))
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
    fn fetches_one_more_row_than_may_be_returned() {
        assert_eq!(budget(10, None).fetch_size(), 11);
        assert_eq!(budget(499, None).fetch_size(), 500);
        assert_eq!(budget(10_000, None).fetch_size(), 500);
        assert_eq!(budget(u64::MAX, None).fetch_size(), 500);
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
    fn nothing_fits_once_a_row_was_left_out() {
        let budget = budget(5, Some(10)).exhausted();
        assert!(budget.truncated);
        assert_eq!(budget.spend(1), None);
    }
}
