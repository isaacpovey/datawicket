mod changed_rows;
mod estimate;
mod new_rows;
mod new_value;
mod queries;
mod read;
mod shape;

use std::time::Duration;

use datawicket_core::{
    engine::{EngineError, Gate, Matched, Preview, PreviewRequest},
    operation::Operation,
};
use pg_query::protobuf::RangeVar;
use read::{Sample, read};
use shape::Shape;
use tokio::time::{Instant, timeout_at};
use tokio_postgres::Client;

use crate::{
    classify::{self, parse_one},
    error::{PostgresError, during_own_query},
    table::{Table, TableName},
};

const TIME_LIMIT: Duration = Duration::from_secs(3);
/// The server enforces the limit. This is for one that stops answering.
const GRACE: Duration = Duration::from_secs(1);
const SAMPLE_ROWS: u8 = 20;

/// Shows what an operation would change without changing anything.
///
/// Never calls a volatile function, not even in the read-only transaction all of this runs in.
pub(crate) async fn preview(
    client: &mut Client,
    request: &PreviewRequest,
) -> Result<Preview, EngineError> {
    let deadline = Instant::now() + TIME_LIMIT;
    let work = async {
        let transaction = client.build_transaction().read_only(true).start().await?;
        let previewer = Previewer {
            client: transaction.client(),
            gate: &*request.gate,
            deadline,
        };
        let preview = match previewer.preview(&request.operation).await {
            Err(PostgresError::NotRebuilt) => unknown(),
            outcome => outcome?,
        };
        transaction.rollback().await?;
        Ok(preview)
    };
    let preview = timeout_at(deadline + GRACE, work).await;
    preview
        .unwrap_or(Err(PostgresError::TimedOut))
        .map_err(|error| during_own_query(&error, TIME_LIMIT))
}

pub(crate) fn unknown() -> Preview {
    matched(Matched::Unknown)
}

fn matched(matched: Matched) -> Preview {
    Preview {
        matched,
        columns: vec![],
        sample: vec![],
    }
}

struct Previewer<'a> {
    client: &'a Client,
    gate: &'a dyn Gate,
    deadline: Instant,
}

impl Previewer<'_> {
    async fn preview(&self, operation: &Operation) -> Result<Preview, PostgresError> {
        self.limit_time().await?;
        if !self.means_the_same_here(operation).await? {
            return Ok(unknown());
        }
        let statement = parse_one(&operation.source).and_then(|statement| statement.stmt?.node);
        let Some(statement) = statement else {
            return Ok(unknown());
        };
        let shown = match Shape::of(&statement) {
            Shape::ChangedRows(rows) => self.changed_rows(rows).await?,
            Shape::NewRows(rows) => self.new_rows(rows).await?,
            Shape::Planned => None,
            Shape::Unknown => return Ok(unknown()),
        };
        match shown {
            Some(preview) => Ok(preview),
            None => Ok(matched(self.estimate(statement).await?)),
        }
    }

    async fn limit_time(&self) -> Result<(), PostgresError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        // Zero would mean no limit.
        let milliseconds = left.as_millis().max(1);
        let limit = format!("set local statement_timeout to {milliseconds}");
        Ok(self.client.batch_execute(&limit).await?)
    }

    /// The operation may come from a tab that has another search path, role or temporary
    /// tables. A preview of some other table would be worse than none.
    async fn means_the_same_here(&self, operation: &Operation) -> Result<bool, PostgresError> {
        Ok(classify::label_one(&operation.source, self.client).await? == *operation)
    }

    /// Asks the gate about a query that is sent right after this. `false` when it must not be
    /// sent, because it would run something volatile. A cast to the type of a column does that
    /// when the type has such a check.
    async fn admit(&self, query: &str) -> Result<bool, PostgresError> {
        let Some(operation) = classify::label_read(query, self.client).await? else {
            return Ok(false);
        };
        self.gate.admit(&operation).await?;
        Ok(true)
    }

    /// `None` when reading them would run something volatile.
    async fn sample(&self, query: &str) -> Result<Option<Sample>, PostgresError> {
        match self.admit(query).await? {
            true => read(self.client, query).await.map(Some),
            false => Ok(None),
        }
    }

    /// `None` when changing it may do something else than it says.
    async fn table(&self, target: &RangeVar) -> Result<Option<Table>, PostgresError> {
        let name = TableName {
            schema: (!target.schemaname.is_empty()).then_some(target.schemaname.as_str()),
            name: &target.relname,
        };
        let table = Table::look_up(self.client, &name).await?;
        Ok(table.filter(|table| table.is_table && !table.has_rules))
    }
}
