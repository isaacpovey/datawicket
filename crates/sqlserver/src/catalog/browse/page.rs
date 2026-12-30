use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, Page, PageContent, PageKey},
    engine::{Gate, Refusal},
    operation::{Operation, Risk},
    value::Value,
};
use tokio::time::timeout;

use super::{
    filter::{Filter, is_one_statement},
    order::{Order, order_at_first},
    statement::{PageRequest, count},
};
use crate::{
    catalog::{
        TIME_LIMIT,
        error::CatalogError,
        object::{find, names},
    },
    connection::{Client, Query, Row},
    error::SqlServerError,
    label::label_one,
    shared::Shared,
    table::Table,
};

pub(crate) struct Browse<'a> {
    pub connection: &'a Shared,
    pub gate: &'a dyn Gate,
}

/// `Session::browse` is not given a gate, and the server has no transactions that only read.
pub(crate) struct ReadsOnly;

#[async_trait]
impl Gate for ReadsOnly {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        match operation.risk {
            Risk::Read => Ok(()),
            Risk::Change | Risk::High => Err(Refusal::Denied),
        }
    }
}

impl Browse<'_> {
    pub(crate) async fn page(&self, request: &BrowseRequest) -> Result<Page, CatalogError> {
        let filter = request.filter.as_deref().map(Filter::parse).transpose()?;
        self.in_time(async |client| {
            let [_, schema, name] = names(&request.object)?;
            find(client, &request.object).await?;
            let table = Table::look_up(client, (Some(schema), name)).await?;
            let table = table.ok_or(CatalogError::Missing)?;
            let order = Order::of(&table, request.sort.as_ref())?;
            let start = request.after.as_ref().map(|key| order.start(key));
            let page = PageRequest {
                place: (schema, name),
                table: &table,
                order: &order,
                filter: filter.as_ref(),
                start: start.transpose()?,
                limit: request.limit,
            };
            let rows = self.read(client, page.query()?).await?;
            page.read(rows)
        })
        .await
    }

    pub(crate) async fn count(&self, request: &CountRequest) -> Result<u64, CatalogError> {
        let filter = request.filter.as_deref().map(Filter::parse).transpose()?;
        let [_, schema, table] = names(&request.object)?;
        let sql = count((schema, table), filter.as_ref());
        self.in_time(async |client| {
            find(client, &request.object).await?;
            let answer = self.read(client, Query::of(&sql)).await?;
            let row = answer
                .rows
                .first()
                .ok_or(SqlServerError::UnexpectedAnswer)?;
            Ok(row.integer(0)?.unsigned_abs())
        })
        .await
    }

    async fn read(
        &self,
        client: &mut Client,
        query: Query,
    ) -> Result<crate::connection::Answer, CatalogError> {
        if !is_one_statement(&query.sql) {
            return Err(CatalogError::NotOneCondition);
        }
        let operation = label_one(client, &query.sql).await?;
        let admitted = self.gate.admit(&operation).await;
        admitted.or(Err(CatalogError::MayChange))?;
        match client.answer(query).await {
            Err(SqlServerError::AnswerTooLarge) => Err(CatalogError::RowTooLarge),
            answer => Ok(answer?),
        }
    }

    async fn in_time<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        timeout(TIME_LIMIT, self.connection.call(work))
            .await
            .or(Err(SqlServerError::TimedOut))?
    }
}

impl PageRequest<'_> {
    fn read(&self, answer: crate::connection::Answer) -> Result<Page, CatalogError> {
        let limit = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let has_more = answer.rows.len() > limit;
        let rows = answer.rows.into_iter().take(limit).map(|Row(row)| row);
        let rows: Vec<_> = rows.collect();
        let next = rows.last().filter(|_| has_more);
        Ok(Page {
            next: next.map(|last| self.key(last)).transpose()?,
            content: PageContent::Rows {
                columns: answer.columns,
                rows,
            },
            order_at_first: order_at_first(self.table),
        })
    }

    fn key(&self, row: &[Value]) -> Result<PageKey, CatalogError> {
        let value = |name: &str| {
            let mut columns = self.table.columns.iter();
            let place = columns.position(|column| column.name == name)?;
            row.get(place).cloned()
        };
        let terms = self.order.terms.iter();
        let values = terms.map(|term| value(&term.name)).collect::<Option<_>>();
        Ok(PageKey(values.ok_or(SqlServerError::UnexpectedAnswer)?))
    }
}
