use std::{num::NonZeroU64, pin::pin};

use datawicket_core::{
    catalog::TypeShare,
    engine::{Limits, PreviewColumn},
    value::Value,
};
use tokio_postgres::Client;

use super::TIME_LIMIT;
use crate::{
    decode::type_name,
    error::PostgresError,
    rows::{Budget, Fetch},
};

/// Rows of a sample can hold large documents.
const MAX_BYTES: u64 = 1024 * 1024;

pub(super) struct Sample {
    pub columns: Vec<PreviewColumn>,
    pub rows: Vec<Vec<Value>>,
}

pub(super) async fn read(client: &Client, sql: &str) -> Result<Sample, PostgresError> {
    // Preparing also proves that there is exactly one statement, which the text protocol
    // below does not ask for.
    let statement = client.prepare(sql).await?;
    if !statement.params().is_empty() {
        return Err(PostgresError::Parameters);
    }
    let types: Vec<_> = statement
        .columns()
        .iter()
        .map(|column| column.type_().clone())
        .collect();
    let mut messages = pin!(client.simple_query_raw(sql).await?);
    let mut budget = Budget::new(&Limits {
        // The queries have a limit of their own.
        rows: NonZeroU64::MAX,
        bytes: NonZeroU64::new(MAX_BYTES),
        time: TIME_LIMIT,
    });
    let mut rows = vec![];
    loop {
        let mut fetch = Fetch {
            messages: messages.as_mut(),
            types: &types,
        };
        let chunk = fetch.next_chunk(budget).await?;
        budget = chunk.budget;
        rows.extend(chunk.rows);
        if chunk.fetched.is_some() {
            break;
        }
    }
    let columns = statement.columns().iter().zip(&types);
    Ok(Sample {
        columns: columns
            .map(|(column, ty)| preview_column(column.name(), type_name(ty)))
            .collect(),
        rows,
    })
}

fn preview_column(name: &str, type_name: String) -> PreviewColumn {
    PreviewColumn {
        name: name.to_owned(),
        types: vec![TypeShare {
            name: type_name,
            share: 1.0,
        }],
    }
}
