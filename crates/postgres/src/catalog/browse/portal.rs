use std::{
    error::Error,
    num::{NonZeroU32, NonZeroU64},
    pin::pin,
};

use bytes::BytesMut;
use datawicket_core::{
    browse::{Page, PageContent, PageKey},
    engine::Limits,
    value::Value,
};
use tokio_postgres::{
    Statement, Transaction,
    types::{Format, IsNull, Kind, ToSql, Type, to_sql_checked},
};

use super::statement::{PageStatement, Parameter};
use crate::{
    catalog::{
        error::CatalogError,
        read::{Answers, MAX_ANSWER_BYTES, ReadOnly, Server, TIME_LIMIT},
    },
    error::PostgresError,
    rows::{Budget, Fetch},
    run::{columns, newest_portal},
};

/// A page that the server is ready to send, as text like every other result.
pub(super) struct Portal<'a> {
    transaction: Transaction<'a>,
    server: Server<'a>,
    /// The server forgets it when this is dropped.
    _open: tokio_postgres::Portal,
    name: String,
    statement: Statement,
    /// How many columns belong to the page. The terms of the order follow.
    shown: usize,
}

/// Rows, each with the terms of the order at its end.
struct Fetched {
    rows: Vec<Vec<Value>>,
    budget: Budget,
    all: bool,
}

impl<'a> Portal<'a> {
    pub(super) async fn open(
        read: ReadOnly<'a>,
        page: &PageStatement,
    ) -> Result<Self, CatalogError> {
        let ReadOnly {
            answers: Answers { transaction, .. },
            mut server,
        } = read;
        let types: Vec<_> = page.parameters.iter().map(type_of).collect();
        let prepared = transaction.prepare_typed(&page.sql, &types);
        let statement = server.wait(prepared).await?;
        let values = page.parameters.iter().map(|value| AsText(&value.text));
        let bound = transaction.bind_raw(&statement, values);
        let open = server.wait(bound).await?;
        let name = server
            .wait(newest_portal(transaction.client()))
            .await?
            .ok_or(PostgresError::MissingPortal)?;
        Ok(Self {
            transaction,
            server,
            _open: open,
            name,
            statement,
            shown: page.columns,
        })
    }

    pub(super) async fn page(mut self, rows: NonZeroU32) -> Result<Page, CatalogError> {
        let limits = Limits {
            rows: rows.into(),
            bytes: NonZeroU64::new(MAX_ANSWER_BYTES),
            time: TIME_LIMIT,
        };
        let types = self.types();
        let mut fetched = Fetched {
            rows: vec![],
            budget: Budget::new(&limits),
            all: false,
        };
        while !fetched.all && !fetched.budget.truncated {
            fetched = self.fetch(fetched, &types).await?;
        }
        let mut columns = columns(&self.statement);
        columns.truncate(self.shown);
        let (rows, next) = fetched.split(self.shown)?;
        Ok(Page {
            content: PageContent::Rows { columns, rows },
            next,
            order_at_first: None,
        })
    }

    async fn fetch(&mut self, so_far: Fetched, types: &[Type]) -> Result<Fetched, CatalogError> {
        let Fetched {
            mut rows,
            mut budget,
            ..
        } = so_far;
        let size = budget.fetch_size();
        let sql = format!("fetch {size} from {}", self.name);
        let sent = self.transaction.client().simple_query_raw(&sql);
        let mut messages = pin!(self.server.wait(sent).await?);
        loop {
            let mut fetch = Fetch {
                messages: messages.as_mut(),
                types,
            };
            let chunk = self.server.wait(fetch.next_chunk(budget)).await?;
            budget = chunk.budget;
            rows.extend(chunk.rows);
            if let Some(count) = chunk.fetched {
                return Ok(Fetched {
                    rows,
                    budget,
                    all: count < size,
                });
            }
        }
    }

    /// The next page sends the terms of the order back as the server wrote them.
    fn types(&self) -> Vec<Type> {
        let types = self.statement.columns().iter().enumerate();
        types
            .map(|(index, column)| match index < self.shown {
                true => column.type_().clone(),
                false => Type::TEXT,
            })
            .collect()
    }
}

impl Fetched {
    /// The key is empty when nothing tells rows apart: there is more, but no way to ask for it.
    fn split(self, shown: usize) -> Result<(Vec<Vec<Value>>, Option<PageKey>), CatalogError> {
        let mut rows = self.rows;
        let terms = rows.last_mut().map(|row| row.split_off(shown));
        for row in &mut rows {
            row.truncate(shown);
        }
        match (self.budget.truncated, terms) {
            (true, None) => Err(CatalogError::RowTooLarge),
            (true, terms) => Ok((rows, terms.map(PageKey))),
            (false, _) => Ok((rows, None)),
        }
    }
}

/// The server reads it as the type of the column it is compared with.
#[derive(Debug)]
struct AsText<'a>(&'a str);

impl ToSql for AsText<'_> {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// Only the number is sent.
fn type_of(parameter: &Parameter) -> Type {
    Type::new(
        String::new(),
        parameter.type_oid,
        Kind::Simple,
        String::new(),
    )
}
