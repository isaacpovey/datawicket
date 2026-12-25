use datawicket_core::engine::{Matched, Preview, PreviewColumn, PreviewRow};

use super::{
    Previewer, SAMPLE_ROWS,
    new_value::{Change, NewValue, shown},
    queries::values,
    shape::NewRows,
};
use crate::{
    classify::Makes,
    error::PostgresError,
    table::{Table, TableColumn},
};

impl Previewer<'_> {
    /// `None` when that would run something volatile, or when one written row can become many.
    pub(super) async fn new_rows(&self, new: NewRows) -> Result<Option<Preview>, PostgresError> {
        let Some(table) = self.table(&new.target).await? else {
            return Ok(None);
        };
        let Some(columns) = columns(&new, &table) else {
            return Ok(None);
        };
        let shown_rows = new.rows.iter().take(SAMPLE_ROWS.into());
        let changes = shown_rows.flat_map(|cells| {
            columns.iter().zip(cells).map(|(column, cell)| Change {
                column,
                cell,
                source: None,
            })
        });
        let new_values = NewValue::of_each(changes.collect(), self.client).await?;
        if new_values
            .iter()
            .any(|value| value.makes == Makes::AnyNumber)
        {
            return Ok(None);
        }
        let rows = new_values.chunks(columns.len());
        let queries = rows
            .clone()
            .map(|row| row.iter().map(|value| value.query.clone()).collect());
        let Some(sample) = self.sample(&values(queries.collect()).await?).await? else {
            return Ok(None);
        };
        let sampled = sample.rows.into_iter().zip(rows);
        Ok(Some(Preview {
            matched: table.row_security.at_best(matched(&new)),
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
}

/// Never empty. `None` when the rows do not fit the columns. The server can say why.
fn columns<'a>(new: &NewRows, table: &'a Table) -> Option<Vec<&'a TableColumn>> {
    let width = new.rows.first()?.len();
    let columns: Vec<_> = match new.columns.as_slice() {
        [] => table.columns.iter().take(width).collect(),
        names => names
            .iter()
            .map(|name| table.column(name))
            .collect::<Option<_>>()?,
    };
    let fits = width > 0 && columns.len() == width && new.rows.iter().all(|row| row.len() == width);
    fits.then_some(columns)
}

fn matched(new: &NewRows) -> Matched {
    match u64::try_from(new.rows.len()) {
        Ok(rows) if new.may_conflict => Matched::Estimate(rows),
        Ok(rows) => Matched::Exact(rows),
        Err(_) => Matched::Unknown,
    }
}
