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
    operation::{Operation, Trait},
};
use pg_query::protobuf::RangeVar;
use read::{Sample, read};
use shape::Shape;
use tokio::time::Instant;
use tokio_postgres::Client;

use crate::{
    classify::{self, ReadQuery},
    error::{PostgresError, during_own_query},
    table::{RowSecurity, Table, TableKind, TableName},
    time_limit::limit_statements,
    tree,
};

/// For the whole preview, from the moment it is asked for.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(3);
/// How much earlier the server gives up, so that its answer is still in time.
const ANSWER_TIME: Duration = Duration::from_millis(250);
const SAMPLE_ROWS: u8 = 20;

/// Shows what an operation would change without changing anything.
///
/// Never calls a volatile function, not even in the read-only transaction all of this runs in.
pub(crate) async fn preview(
    client: &mut Client,
    asked: (&PreviewRequest, Instant),
) -> Result<Preview, EngineError> {
    read_only(client, asked)
        .await
        .map_err(|error| during_own_query(&error, TIME_LIMIT))
}

async fn read_only(
    client: &mut Client,
    (request, deadline): (&PreviewRequest, Instant),
) -> Result<Preview, PostgresError> {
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
}

pub(crate) fn unknown() -> Preview {
    Preview::without_rows(Matched::Unknown)
}

impl RowSecurity {
    /// A policy may show rows that another one does not let the statement change. The policies
    /// may count in the tab even when they do not here, because it can have another role.
    fn at_best(self, matched: Matched) -> Matched {
        match (self, matched) {
            (Self::Enabled, Matched::Exact(rows)) => Matched::Estimate(rows),
            (
                Self::Enabled,
                Matched::WhenCounted(_)
                | Matched::Estimate(_)
                | Matched::Unknown
                | Matched::DependsOnEarlier,
            )
            | (Self::Disabled, _) => matched,
        }
    }
}

struct Previewer<'a> {
    client: &'a Client,
    gate: &'a dyn Gate,
    deadline: Instant,
}

impl Previewer<'_> {
    async fn preview(&self, operation: &Operation) -> Result<Preview, PostgresError> {
        if operation.traits.contains(&Trait::NotUnderstood) {
            return Ok(unknown());
        }
        self.limit_time().await?;
        if !self.means_the_same_here(operation).await? {
            return Ok(unknown());
        }
        let Some(statement) = tree::from_sql(operation.source.clone()).await else {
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
            None => Ok(Preview::without_rows(self.estimate(statement).await?)),
        }
    }

    async fn limit_time(&self) -> Result<(), PostgresError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        Ok(limit_statements(self.client, left.saturating_sub(ANSWER_TIME)).await?)
    }

    /// The operation may come from a tab that has another search path, role or temporary
    /// tables. A preview of some other table would be worse than none.
    async fn means_the_same_here(&self, operation: &Operation) -> Result<bool, PostgresError> {
        Ok(classify::label_one(&operation.source, self.client).await? == *operation)
    }

    /// Asks the gate about a query that is sent right after this. `None` when it must not be
    /// sent, because it would run something volatile. A cast to the type of a column does that
    /// when the type has such a check.
    async fn admit(&self, query: &str) -> Result<Option<ReadQuery>, PostgresError> {
        let Some(query) = classify::label_read(query, self.client).await? else {
            return Ok(None);
        };
        self.gate.admit(&query.operation).await?;
        Ok(Some(query))
    }

    /// `None` when reading them would run something volatile.
    async fn sample(&self, query: &str) -> Result<Option<Sample>, PostgresError> {
        match self.admit(query).await? {
            Some(_) => read(self.client, query).await.map(Some),
            None => Ok(None),
        }
    }

    /// `None` when changing it may do something else than it says.
    async fn table(&self, target: &RangeVar) -> Result<Option<Table>, PostgresError> {
        let name = TableName {
            schema: (!target.schemaname.is_empty()).then_some(target.schemaname.as_str()),
            name: &target.relname,
        };
        let table = Table::look_up(self.client, &name).await?;
        Ok(table.filter(|table| table.kind != TableKind::NotATable && !table.has_rules))
    }
}
