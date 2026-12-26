//! Shows what a change would do. It reads the documents with a script of its own, so a preview
//! passes the same labels, gate and limits as any other script.

mod change;
mod shown;
#[cfg(test)]
mod tests;

use std::{num::NonZeroU64, time::Duration};

use datawicket_core::{
    connection::TabId,
    engine::{
        EngineError, Limits, Matched, Preview, PreviewRequest, Returned, RunEvent, RunHandle,
        RunRequest,
    },
    operation::Risk,
    value::Value,
};
use mongodb::bson::Bson;
use tokio_util::sync::CancellationToken;

use crate::{
    script::{Connected, Reach, Scripts, filter_label, may_match_others},
    value::{sent_value, to_shell_text},
};
use change::WrittenChange;
pub(crate) use change::written_collection;

const TIME_LIMIT: Duration = Duration::from_secs(3);
const SAMPLE: NonZeroU64 = NonZeroU64::MIN.saturating_add(19);
/// Without a limit, a run does not keep the documents it read.
const BYTE_LIMIT: NonZeroU64 = NonZeroU64::new(64 * 1024 * 1024).unwrap();
const INDEX_OF_FIND: usize = 0;
const INDEX_OF_COUNT: usize = 1;

impl Scripts {
    pub(crate) async fn preview(
        &self,
        connected: Connected,
        request: PreviewRequest,
    ) -> Result<Preview, EngineError> {
        let default_database = self.database_of(request.database.clone())?;
        let change = WrittenChange::of(&request.operation, &default_database)
            // JavaScript in a filter could do anything
            .filter(|change| filter_label(&change.filter).risk == Risk::Read);
        let Some(change) = change else {
            return Ok(unknown());
        };
        let Some(source) = script(&change, &default_database) else {
            return Ok(unknown());
        };
        let run = self.run(
            connected,
            RunRequest {
                tab: TabId::generate(),
                source,
                database: request.database,
                schema: None,
                on: None,
                limits: Limits {
                    rows: SAMPLE,
                    bytes: Some(BYTE_LIMIT),
                    time: TIME_LIMIT,
                },
                read_only: true,
                gate: request.gate,
                cancel: CancellationToken::new(),
            },
        )?;
        let found = Found::by(run).await?;
        let matched = match found.count {
            // It would make a document instead
            Some(0) if change.upserts() => Matched::Unknown,
            Some(count) if may_match_others(&change.filter) => Matched::WhenCounted(count),
            Some(count) => Matched::Exact(count),
            None => Matched::Unknown,
        };
        Ok(Preview {
            matched,
            ..shown::sample(&change, &found.documents)
        })
    }
}

fn unknown() -> Preview {
    Preview::without_rows(Matched::Unknown)
}

/// Reads some of the documents and counts them all. `None` when a script cannot say it.
fn script(change: &WrittenChange, default_database: &str) -> Option<String> {
    let on = change.namespace.in_shell(default_database);
    let filter = shell_text(&change.filter.clone().into())?;
    let mut reading = change.find_options()?;
    let mut counting = change.count_options()?;
    match change.reach {
        Reach::One => {
            reading.insert("limit", 1);
            counting.insert("limit", 1);
        }
        Reach::Many => {
            reading.insert("limit", i64::try_from(SAMPLE.get()).ok()?);
        }
    }
    let (reading, counting) = (shell_text(&reading.into())?, shell_text(&counting.into())?);
    Some(format!(
        "for (const _ of {on}.find({filter}, null, {reading})) {{}}
        {on}.countDocuments({filter}, {counting})"
    ))
}

/// `None` for what mongosh cannot write.
fn shell_text(value: &Bson) -> Option<String> {
    to_shell_text(&sent_value(value).ok()?).ok()
}

#[derive(Default)]
struct Found {
    documents: Vec<Value>,
    /// `None` when that took too long.
    count: Option<u64>,
}

impl Found {
    async fn by(mut run: RunHandle) -> Result<Self, EngineError> {
        let mut found = Self::default();
        while let Some(event) = run.events.recv().await {
            match event {
                RunEvent::OperationDone {
                    index,
                    returned: Some(returned),
                    ..
                } => found.keep(index, returned),
                RunEvent::Finished(
                    Ok(_) | Err(EngineError::TimedOut(_) | EngineError::Query { .. }),
                ) => return Ok(found),
                RunEvent::Finished(Err(error)) => return Err(error),
                RunEvent::OperationDone { returned: None, .. }
                | RunEvent::Started { .. }
                | RunEvent::Columns(_)
                | RunEvent::Rows(_)
                | RunEvent::MoreItems(_)
                | RunEvent::Result { .. }
                | RunEvent::Print(_)
                | RunEvent::Notice(_) => {}
            }
        }
        Err(EngineError::Lost)
    }

    fn keep(&mut self, index: usize, returned: Returned) {
        if index == INDEX_OF_FIND {
            self.documents = returned.values;
        } else if index == INDEX_OF_COUNT {
            self.count = returned.values.first().and_then(count);
        }
    }
}

fn count(value: &Value) -> Option<u64> {
    if let Value::Int32(count) = value {
        return u64::try_from(*count).ok();
    }
    let Value::Int64(count) = value else {
        return None;
    };
    u64::try_from(*count).ok()
}
