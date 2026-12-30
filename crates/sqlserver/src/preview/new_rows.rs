use datawicket_core::engine::{Matched, Preview, PreviewRow};

use super::{Previewer, SAMPLE_ROWS, preview_columns, shape::NewRows};
use crate::{
    connection::Row,
    error::SqlServerError,
    sql::quoted,
    table::{Exception, Table, TableColumn},
};

impl Previewer<'_> {
    pub(super) async fn new_rows(
        &mut self,
        new: NewRows<'_>,
    ) -> Result<Option<Preview>, SqlServerError> {
        let Some(table) = self.table(&new.target).await? else {
            return Ok(None);
        };
        let Some(columns) = columns(&new, &table) else {
            return Ok(None);
        };
        let rows = new.rows.iter().take(SAMPLE_ROWS).enumerate();
        let rows = rows.map(|(place, row)| {
            let cells = row.iter().zip(&columns);
            let cells = cells.map(|(cell, column)| cell.query(&column.type_name));
            format!("({place}, {})", cells.collect::<Vec<_>>().join(", "))
        });
        let names: Vec<_> = columns.iter().map(|column| column.quoted()).collect();
        let names = names.join(", ");
        let mut place = "place".to_owned();
        while table.named(&place).is_some() {
            place.push('_');
        }
        let place = quoted(&place);
        let sql = format!(
            "select {names} from (values {}) a ({place}, {names}) order by {place}",
            rows.collect::<Vec<_>>().join(", ")
        );
        let Some(sample) = self.read(sql).await? else {
            return Ok(None);
        };
        let rows = sample.rows.into_iter().zip(&new.rows);
        let rows = rows.map(|(Row(computed), cells)| PreviewRow {
            before: vec![],
            after: Some(
                computed
                    .into_iter()
                    .zip(cells)
                    .map(|(computed, cell)| cell.shown(computed))
                    .collect(),
            ),
        });
        let rows = rows.collect();
        Ok(Some(Preview {
            matched: matched((new.rows.len(), &table)),
            columns: preview_columns(sample.columns),
            sample: rows,
        }))
    }
}

fn matched((rows, table): (usize, &Table)) -> Matched {
    let drops_some = table.exceptions.contains(&Exception::DropsDuplicates);
    match u64::try_from(rows) {
        Ok(count) if drops_some => Matched::Estimate(count),
        Ok(count) => Matched::Exact(count),
        Err(_) => Matched::Unknown,
    }
}

/// `None` when the rows do not fit the columns. The server can say why.
fn columns<'a>(new: &NewRows<'_>, table: &'a Table) -> Option<Vec<&'a TableColumn>> {
    let columns: Vec<_> = match new.columns.as_slice() {
        [] if table.has_hidden_columns => return None,
        [] => {
            let columns = table.columns.iter();
            columns.filter(|column| !column.is_generated).collect()
        }
        names => names
            .iter()
            .map(|name| table.named(name))
            .collect::<Option<_>>()?,
    };
    let fits = new.rows.iter().all(|row| row.len() == columns.len());
    fits.then_some(columns)
}
