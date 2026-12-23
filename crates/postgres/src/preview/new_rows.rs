use datawicket_core::engine::{Matched, Preview, PreviewColumn, PreviewRow};

use super::{
    Previewer, SAMPLE_ROWS,
    new_value::{Change, NewValue, shown},
    queries::values,
    shape::NewRows,
};
use crate::{
    error::PostgresError,
    table::{Table, TableColumn},
};

impl Previewer<'_> {
    pub(super) async fn new_rows(&self, new: NewRows) -> Result<Option<Preview>, PostgresError> {
        let Some(table) = self.table(&new.target).await? else {
            return Ok(None);
        };
        let Some(columns) = columns(&new, &table) else {
            return Ok(None);
        };
        let rows = self.new_values(&new, &columns).await?;
        let queries = rows
            .iter()
            .map(|row| row.iter().map(|value| value.query.clone()).collect());
        let Some(sample) = self.sample(&values(queries.collect())?).await? else {
            return Ok(None);
        };
        let sampled = sample.rows.into_iter().zip(&rows);
        Ok(Some(Preview {
            matched: matched(&new),
            columns: columns
                .iter()
                .zip(sample.columns)
                .map(|(column, sampled)| PreviewColumn {
                    name: column.name.clone(),
                    ..sampled
                })
                .collect(),
            sample: sampled
                .map(|(computed, row)| PreviewRow {
                    before: vec![],
                    after: Some(shown(computed, row)),
                })
                .collect(),
        }))
    }

    async fn new_values(
        &self,
        new: &NewRows,
        columns: &[&TableColumn],
    ) -> Result<Vec<Vec<NewValue>>, PostgresError> {
        let mut rows = vec![];
        for cells in new.rows.iter().take(SAMPLE_ROWS.into()) {
            let mut row = vec![];
            for (column, cell) in columns.iter().zip(cells) {
                let source = None;
                let change = Change {
                    column,
                    cell,
                    source,
                };
                row.push(NewValue::of(change, self.client).await?);
            }
            rows.push(row);
        }
        Ok(rows)
    }
}

/// `None` when the rows do not fit the columns. The server can say why.
fn columns<'a>(new: &NewRows, table: &'a Table) -> Option<Vec<&'a TableColumn>> {
    let width = new.rows.first()?.len();
    let columns: Vec<_> = match new.columns.as_slice() {
        [] => table.columns.iter().take(width).collect(),
        names => names
            .iter()
            .map(|name| table.column(name))
            .collect::<Option<_>>()?,
    };
    let fits = columns.len() == width && new.rows.iter().all(|row| row.len() == width);
    fits.then_some(columns)
}

fn matched(new: &NewRows) -> Matched {
    match u64::try_from(new.rows.len()) {
        Ok(rows) if new.may_conflict => Matched::Estimate(rows),
        Ok(rows) => Matched::Exact(rows),
        Err(_) => Matched::Unknown,
    }
}
