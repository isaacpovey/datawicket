mod statement;

use std::{collections::BTreeSet, time::Duration};

use datawicket_core::{
    edit::{PlannedEdit, RowChange, RowEdit},
    engine::{EditRequest, EngineError},
    operation::Operation,
};
use tokio_postgres::{Client, IsolationLevel, types::ToSql};

use self::statement::{Literals, NOT_A_TABLE, Parameters, statement};
use crate::{
    classify,
    error::{PostgresError, during_own_query},
    table::{Table, TableName},
    tree,
};

/// Mostly for waiting until someone else's transaction lets go of a row.
const TIME_LIMIT: Duration = Duration::from_secs(30);

pub(crate) fn plan(edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
    edits
        .iter()
        .map(|edit| {
            Ok(PlannedEdit {
                source: tree::to_shown_sql(statement(edit, &mut Literals)?)?,
            })
        })
        .collect::<Result<_, PostgresError>>()
        .map_err(|error| during_own_query(&error, TIME_LIMIT))
}

/// Saves all of them or none.
pub(crate) async fn apply(client: &mut Client, request: &EditRequest) -> Result<(), EngineError> {
    save(client, request)
        .await
        .map_err(|error| during_own_query(&error, TIME_LIMIT))
}

async fn save(client: &mut Client, request: &EditRequest) -> Result<(), PostgresError> {
    // Whatever the server's defaults are. Under a stricter level, a row that someone else
    // changed would be an error of the server instead of one that no longer matches.
    let transaction = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .read_only(false)
        .start()
        .await?;
    let limit = format!("set local statement_timeout to {}", TIME_LIMIT.as_millis());
    transaction.batch_execute(&limit).await?;
    for edit in &request.edits {
        let prepared = Prepared::of(edit, transaction.client()).await?;
        request.gate.admit(&prepared.operation).await?;
        let changed = prepared.run(transaction.client()).await?;
        // A trigger may drop the change, and tables that inherit from this one may have
        // another row with the same key.
        if changed != 1 {
            transaction.rollback().await?;
            return Err(PostgresError::Conflict);
        }
    }
    Ok(transaction.commit().await?)
}

struct Prepared {
    operation: Operation,
    sql: String,
    bound: Vec<Option<String>>,
}

impl Prepared {
    async fn of(edit: &RowEdit, client: &Client) -> Result<Self, PostgresError> {
        let shown = tree::to_shown_sql(statement(edit, &mut Literals)?)?;
        let table = table(edit, client).await?;
        let mut parameters = Parameters {
            table: &table,
            bound: vec![],
        };
        let sql = tree::to_sql(statement(edit, &mut parameters)?)?;
        let bound = parameters.bound;
        let label = classify::label_one(&sql, client).await?;
        Ok(Self {
            operation: Operation {
                source: shown,
                ..label
            },
            sql,
            bound,
        })
    }

    async fn run(&self, client: &Client) -> Result<u64, tokio_postgres::Error> {
        let values: Vec<_> = self
            .bound
            .iter()
            .map(|value| -> &(dyn ToSql + Sync) { value })
            .collect();
        client.execute(&self.sql, &values).await
    }
}

/// The table of an edit, if rows in it can be told apart by the key of the edit.
async fn table(edit: &RowEdit, client: &Client) -> Result<Table, PostgresError> {
    let [database, schema, name] = edit.object.path.as_slice() else {
        return Err(NOT_A_TABLE);
    };
    let name = TableName {
        schema: Some(schema),
        name,
    };
    let table = Table::look_up(client, &name).await?.ok_or(NOT_A_TABLE)?;
    if !table.is_table || table.database != *database {
        return Err(NOT_A_TABLE);
    }
    match &edit.change {
        RowChange::Insert { .. } => Ok(table),
        RowChange::Update { key, .. } | RowChange::Delete { key } => {
            let used: BTreeSet<_> = key.iter().map(|(column, _)| column).collect();
            let is_unique = table
                .unique_keys
                .iter()
                .any(|key| key.columns.iter().collect::<BTreeSet<_>>() == used);
            is_unique.then_some(table).ok_or(PostgresError::NotEditable(
                "editing a table by columns that are not a key",
            ))
        }
    }
}
