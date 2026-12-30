mod statement;

use std::{collections::BTreeSet, time::Duration};

use datawicket_core::{
    edit::{PlannedEdit, RowChange, RowEdit},
    engine::EditRequest,
    operation::Operation,
    value::Value,
};
use mssql_tds::datatypes::sqltypes::SqlType;

use self::statement::{Literals, NO_DOCUMENTS, NOT_A_TABLE, Parameters, statement};
use crate::{
    connection::{Client, Query},
    encode::encode,
    error::SqlServerError,
    label::label_one,
    table::{Sort, Table, TableColumn},
};

/// Mostly for waiting until someone else's transaction lets go of a row.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(30);

/// Whatever the server's defaults are. Under a stricter level, a row that someone else changed
/// would be an error of the server instead of one that no longer matches.
const BEGIN: &str =
    "set xact_abort on; set transaction isolation level read committed; begin transaction";

pub(crate) fn plan(edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, SqlServerError> {
    let planned = edits.iter().map(|edit| {
        Ok(PlannedEdit {
            source: statement(edit, &mut Literals)?,
        })
    });
    planned.collect()
}

/// Saves all of them or none. The caller drops the connection of one that failed, which rolls
/// back what it did.
pub(crate) async fn apply(
    client: &mut Client,
    request: &EditRequest,
) -> Result<(), SqlServerError> {
    client.run(BEGIN).await?;
    for (index, edit) in request.edits.iter().enumerate() {
        let prepared = Prepared::of(edit, client).await?;
        request.gate.admit(&prepared.operation).await?;
        let table = prepared.table.clone();
        let changed = prepared.run(client).await?;
        // Someone else was first, or a trigger dropped the change.
        if changed != 1 {
            return Err(SqlServerError::Conflict { edit: index });
        }
        // A new column, a trigger that runs instead, or another table with this name may have
        // come before the edit. From then on, it keeps others from changing the table.
        if self::table(edit, client).await? != table {
            return Err(SqlServerError::NotEditable(
                "saving to a table that changed at the same time",
            ));
        }
    }
    // A trigger can end the transaction. Then there is nothing left to commit, and what came
    // after it is saved already.
    if !client.tds.has_active_transaction() {
        return Err(SqlServerError::NotEditable(
            "saving to a table with a trigger that ends the transaction",
        ));
    }
    client.run("commit transaction").await
}

struct Prepared {
    table: Table,
    operation: Operation,
    sql: String,
    bound: Vec<SqlType>,
}

impl Prepared {
    async fn of(edit: &RowEdit, client: &mut Client) -> Result<Self, SqlServerError> {
        let shown = statement(edit, &mut Literals)?;
        let table = table(edit, client).await?;
        keeps_every_letter(client, (&table, &edit.change)).await?;
        let mut parameters = Parameters {
            table: &table,
            bound: vec![],
        };
        let sql = statement(edit, &mut parameters)?;
        let bound = parameters.bound;
        let label = label_one(client, &sql).await?;
        Ok(Self {
            operation: Operation {
                source: shown,
                ..label
            },
            table,
            sql,
            bound,
        })
    }

    /// How many rows changed, without those that a trigger changed.
    async fn run(self, client: &mut Client) -> Result<i64, SqlServerError> {
        let query = Query {
            sql: format!("{}; select @@rowcount", self.sql),
            parameters: self.bound,
        };
        let rows = client.rows(query).await?;
        let counted = rows.last().ok_or(SqlServerError::UnexpectedAnswer)?;
        counted.integer(0)
    }
}

/// The server would store a `?` for a letter that the column cannot hold, and say nothing.
async fn keeps_every_letter(
    client: &mut Client,
    (table, change): (&Table, &RowChange),
) -> Result<(), SqlServerError> {
    let new: Vec<(&String, &Value)> = match change {
        RowChange::Insert { fields } => fields.iter().map(|(name, value)| (name, value)).collect(),
        RowChange::Update { fields, .. } => {
            let changed = fields.iter();
            let changed = changed.filter_map(|field| Some((field.path.first()?, &field.after)));
            changed.collect()
        }
        RowChange::Delete { .. } | RowChange::Replace { .. } => return Ok(()),
    };
    for (name, value) in new {
        let Value::Text(text) = value else { continue };
        let test = table
            .column(name)
            .and_then(|column| column.loses_letters("@p0"));
        let Some(test) = test.filter(|_| !text.is_ascii()) else {
            continue;
        };
        let query = Query {
            sql: format!("select 1 where {test}"),
            parameters: vec![encode(value)?.parameter()],
        };
        if !client.rows(query).await?.is_empty() {
            return Err(SqlServerError::NotEditable(
                "a letter that the character set of this column does not have",
            ));
        }
    }
    Ok(())
}

/// The table of an edit, if rows in it can be told apart by the key of the edit.
async fn table(edit: &RowEdit, client: &mut Client) -> Result<Table, SqlServerError> {
    let [database, schema, name] = edit.object.path.as_slice() else {
        return Err(NOT_A_TABLE);
    };
    let here = client.rows(Query::of("select db_name()")).await?;
    if here.first().map(|row| row.text(0)).transpose()?.as_ref() != Some(database) {
        return Err(NOT_A_TABLE);
    }
    let table = Table::look_up(client, (Some(schema), name)).await?;
    let table = table.ok_or(NOT_A_TABLE)?;
    match table.sort {
        Sort::Table => {}
        Sort::View => return Err(NOT_A_TABLE),
        // The server counts the rows that such a trigger was given, not those that it changed.
        Sort::TableWithOwnRules => {
            return Err(SqlServerError::NotEditable(
                "editing a table with a trigger that runs instead of the change",
            ));
        }
    }
    match &edit.change {
        RowChange::Insert { .. } => {}
        RowChange::Update { key, .. } => check_key(&table, key)?,
        RowChange::Delete { key, before } => {
            check_key(&table, key)?;
            check_is_whole(&table, before)?;
        }
        RowChange::Replace { .. } => return Err(NO_DOCUMENTS),
    }
    Ok(table)
}

fn check_key(table: &Table, key: &[(String, Value)]) -> Result<(), SqlServerError> {
    let is_key = table.is_key(&names(key));
    is_key.then_some(()).ok_or(SqlServerError::NotEditable(
        "editing a table by columns that are not a key",
    ))
}

/// A column can be missing because this user may not read it, or because it is new. Nobody could
/// say then whether it changed.
fn check_is_whole(table: &Table, row: &[(String, Value)]) -> Result<(), SqlServerError> {
    let columns = table.columns.iter().map(|TableColumn { name, .. }| name);
    let is_whole = !table.has_hidden_columns && names(row) == columns.collect::<BTreeSet<_>>();
    is_whole.then_some(()).ok_or(SqlServerError::NotEditable(
        "deleting a row that was not read with all its columns",
    ))
}

fn names(fields: &[(String, Value)]) -> BTreeSet<&String> {
    fields.iter().map(|(name, _)| name).collect()
}
