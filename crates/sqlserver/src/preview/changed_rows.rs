use datawicket_core::engine::{Matched, Preview, PreviewRow};

use super::{
    Previewer, SAMPLE_ROWS, preview_columns,
    shape::{Cell, ChangedRows},
};
use crate::{
    connection::Row,
    error::SqlServerError,
    table::{Exception, Table, TableColumn},
};

/// A column of the sample, and what an `update` puts in it.
type ShownColumn<'a> = (&'a TableColumn, Option<&'a Cell<'a>>);

impl Previewer<'_> {
    /// Counts the rows and reads some.
    pub(super) async fn changed_rows(
        &mut self,
        (changed, uses_views): (ChangedRows<'_>, bool),
    ) -> Result<Option<Preview>, SqlServerError> {
        let Some(table) = self.table(&changed.target).await? else {
            return Ok(None);
        };
        let Some(columns) = shown_columns(&changed, &table) else {
            return Ok(None);
        };
        // On a line of its own, because the end may be a comment.
        let filter = changed.filter;
        let filter = filter.map_or_else(String::new, |filter| format!(" where ({filter}\n)"));
        let from = format!("from {}{filter}", changed.target_source);
        let is_update = !changed.assignments.is_empty();
        let old = columns.iter().map(|(column, _)| column.quoted());
        let new = columns.iter().filter(|_| is_update).map(|(column, cell)| {
            cell.map_or_else(|| column.quoted(), |cell| cell.query(&column.type_name))
        });
        // Both from the same moment.
        let values: Vec<_> = old.chain(new).collect();
        let sample = format!("select top ({SAMPLE_ROWS}) {} {from}", values.join(", "));
        let Some(sample) = self.read(sample).await? else {
            return Ok(None);
        };
        let rows = sample.rows.into_iter().map(|Row(mut before)| {
            let after = before.split_off(columns.len());
            let after = after.into_iter().zip(&columns);
            let after = after.map(|(computed, (_, cell))| match cell {
                Some(cell) => cell.shown(computed),
                None => computed,
            });
            PreviewRow {
                after: is_update.then(|| after.collect()),
                before,
            }
        });
        let rows = rows.collect();
        let count = self.count(format!("select count_big(*) {from}")).await?;
        let mut shown = preview_columns(sample.columns);
        shown.truncate(columns.len());
        Ok(Some(Preview {
            matched: match count {
                None => Matched::Unknown,
                Some(count) if changed.is_changing || uses_views => Matched::WhenCounted(count),
                // A policy may show rows that another one does not let the statement change.
                Some(count) if table.exceptions.contains(&Exception::Policy) => {
                    Matched::Estimate(count)
                }
                Some(count) => Matched::Exact(count),
            },
            columns: shown,
            sample: rows,
        }))
    }
}

/// The primary key and then the changed columns, or every column for a `delete`. `None` when the
/// table has no such column.
fn shown_columns<'a>(
    changed: &'a ChangedRows<'a>,
    table: &'a Table,
) -> Option<Vec<ShownColumn<'a>>> {
    if changed.assignments.is_empty() {
        return Some(table.columns.iter().map(|column| (column, None)).collect());
    }
    let assigned = changed.assignments.iter();
    let assigned = assigned.map(|(name, cell)| Some((table.named(name)?, Some(cell))));
    let assigned: Vec<_> = assigned.collect::<Option<_>>()?;
    let unchanged = table.primary_key.iter();
    let unchanged = unchanged.filter_map(|name| table.column(name));
    let unchanged = unchanged
        .filter(|column| {
            !assigned
                .iter()
                .any(|(changed, _)| changed.name == column.name)
        })
        .map(|column| (column, None));
    Some(unchanged.chain(assigned.iter().copied()).collect())
}
