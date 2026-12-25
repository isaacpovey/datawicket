use datawicket_core::engine::{Matched, Preview, PreviewRow};
use tokio_postgres::error::SqlState;

use super::{
    Previewer,
    new_value::{Change, NewValue, shown},
    queries::Source,
    shape::{Assignment, Cell, ChangedRows},
};
use crate::{
    classify::Answer,
    error::PostgresError,
    table::{Table, TableColumn},
    tree,
};

/// A column of the sample, and what an `update` puts in it.
type ShownColumn<'a> = (&'a TableColumn, Option<&'a Cell>);

impl Previewer<'_> {
    /// Counts the rows and reads some. `None` when that would run something volatile.
    pub(super) async fn changed_rows(
        &self,
        changed: ChangedRows,
    ) -> Result<Option<Preview>, PostgresError> {
        let source = Source {
            target: &changed.target,
            filter: changed.filter.as_deref(),
        };
        let Some(table) = self.table(&changed.target).await? else {
            return Ok(None);
        };
        let sample = match changed.assignments.as_slice() {
            [] => self.deleted(source, &table).await?,
            assignments => match shown_columns(assignments, &table) {
                Some(columns) => self.updated(source, &columns).await?,
                None => None,
            },
        };
        let Some(sample) = sample else {
            return Ok(None);
        };
        self.limit_time().await?;
        Ok(Some(Preview {
            matched: self.count(source).await?,
            ..sample
        }))
    }

    async fn count(&self, source: Source<'_>) -> Result<Matched, PostgresError> {
        let query = source.count().await?;
        let Some(admitted) = self.admit(&query).await? else {
            return Ok(Matched::Unknown);
        };
        let counted = match admitted.answer {
            Answer::TheSame => Matched::Exact,
            Answer::MayDiffer => Matched::WhenCounted,
        };
        match self.client.query_typed_one(&query, &[]).await {
            Ok(row) => {
                let count: i64 = row.try_get(0)?;
                let matched = u64::try_from(count).map_or(Matched::Unknown, counted);
                Ok(admitted.row_security.at_best(matched))
            }
            // The sample is still worth showing.
            Err(error) if error.code() == Some(&SqlState::QUERY_CANCELED) => Ok(Matched::Unknown),
            Err(error) => Err(error.into()),
        }
    }

    async fn deleted(
        &self,
        source: Source<'_>,
        table: &Table,
    ) -> Result<Option<Preview>, PostgresError> {
        let columns = table.columns.iter();
        let values = columns.map(|column| tree::column(source.alias(), &column.name));
        let query = source.first_rows(values.collect()).await?;
        let Some(sample) = self.sample(&query).await? else {
            return Ok(None);
        };
        let rows = sample.rows.into_iter();
        Ok(Some(Preview {
            matched: Matched::Unknown,
            columns: sample.columns,
            sample: rows
                .map(|before| PreviewRow {
                    before,
                    after: None,
                })
                .collect(),
        }))
    }

    /// Reads the old and the new values of a row together, so both are from the same moment.
    /// The unchanged columns come first.
    async fn updated(
        &self,
        source: Source<'_>,
        columns: &[ShownColumn<'_>],
    ) -> Result<Option<Preview>, PostgresError> {
        let changes = columns.iter().filter_map(|(column, cell)| {
            Some(Change {
                column,
                cell: (*cell)?,
                source: Some(source),
            })
        });
        let changed = NewValue::of_each(changes.collect(), self.client).await?;
        let unchanged = columns
            .iter()
            .filter(|(_, cell)| cell.is_none())
            .map(|(column, _)| NewValue::unchanged(tree::column(source.alias(), &column.name)));
        let new: Vec<_> = unchanged.chain(changed).collect();
        let old_values = columns
            .iter()
            .map(|(column, _)| tree::column(source.alias(), &column.name));
        let new_values = new.iter().map(|value| value.query.clone());
        let query = source
            .first_rows(old_values.chain(new_values).collect())
            .await?;
        let Some(sample) = self.sample(&query).await? else {
            return Ok(None);
        };
        let rows = sample.rows.into_iter().map(|mut before| {
            let after = before.split_off(columns.len());
            PreviewRow {
                before,
                after: Some(shown(after, &new)),
            }
        });
        Ok(Some(Preview {
            matched: Matched::Unknown,
            sample: rows.collect(),
            columns: sample.columns.into_iter().take(columns.len()).collect(),
        }))
    }
}

/// The primary key and then the changed columns. `None` when the table has no such column.
fn shown_columns<'a>(
    assignments: &'a [Assignment],
    table: &'a Table,
) -> Option<Vec<ShownColumn<'a>>> {
    let changed: Vec<_> = assignments
        .iter()
        .map(|assignment| Some((table.column(&assignment.column)?, Some(&assignment.value))))
        .collect::<Option<_>>()?;
    let key = table.unique_keys.iter().find(|key| key.is_primary);
    let unchanged = key
        .into_iter()
        .flat_map(|key| &key.columns)
        .filter(|name| {
            !assignments
                .iter()
                .any(|assignment| assignment.column == **name)
        })
        .filter_map(|name| Some((table.column(name)?, None)));
    Some(unchanged.chain(changed).collect())
}
