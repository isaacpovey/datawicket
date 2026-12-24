use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::ObjectRef,
    engine::{Gate, Refusal},
    operation::{Operation, Risk},
};
use tokio::time::timeout;
use tokio_postgres::{Row, types::Type};

use super::{
    filter::Filter,
    order::{Place, Start, Table, TableColumn},
    portal::Portal,
    statement::{PageRequest, PageStatement},
};
use crate::{
    catalog::{
        error::CatalogError,
        object::names,
        read::{Parameter, Query, ReadOnly, SearchPath, TIME_LIMIT},
    },
    classify::label_one,
    connection::Connection,
    error::PostgresError,
    shared::Shared,
};

pub(crate) struct Browse<'a> {
    pub connection: &'a Shared,
    pub gate: &'a dyn Gate,
}

/// `Session::browse` is not given a gate. A filter can call functions that a read-only
/// transaction does not stop, such as `pg_terminate_backend`.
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
        self.in_time(async |connection| {
            let table = table(connection, &request.object).await?;
            let statement = statement(request, (&table, filter.as_ref()))?;
            let mut read = ReadOnly::begin(connection, SearchPath::AsConnected).await?;
            self.admit(&statement.sql, &mut read).await?;
            let portal = Portal::open(read, &statement).await?;
            let page = portal.page(request.limit).await?;
            let order_at_first = table.order_at_first();
            Ok(Page {
                order_at_first,
                ..page
            })
        })
        .await
    }

    /// Each transaction has this limit too, but there may be two, after waiting for a turn.
    pub(super) async fn in_time<T>(
        &self,
        work: impl AsyncFnOnce(&mut Connection) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        timeout(TIME_LIMIT, self.connection.call(work))
            .await
            .or(Err(PostgresError::TimedOut))?
    }

    /// Labels the query in the transaction it then runs in.
    pub(super) async fn admit(
        &self,
        sql: &str,
        read: &mut ReadOnly<'_>,
    ) -> Result<(), CatalogError> {
        let client = read.answers.transaction.client();
        let operation = read.server.wait(label_one(sql, client)).await?;
        let admitted = self.gate.admit(&operation).await;
        admitted.or(Err(CatalogError::MayChange))
    }
}

fn statement(
    request: &BrowseRequest,
    (table, filter): (&Table, Option<&Filter>),
) -> Result<PageStatement, CatalogError> {
    let [_, schema, name] = names(&request.object)?;
    let order = table.order(request.sort.as_ref())?;
    let start = request
        .after
        .as_ref()
        .map(|key| Start::parse(&order, key))
        .transpose()?;
    let page = PageRequest {
        schema,
        table: name,
        columns: table.columns.iter().map(|column| &*column.name).collect(),
        order: &order,
        filter,
        start: start.as_ref(),
        limit: request.limit,
    };
    Ok(page.statement())
}

async fn table(connection: &mut Connection, object: &ObjectRef) -> Result<Table, CatalogError> {
    let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
    let oid = read.find_relation(object).await?.oid;
    let answers = &read.answers;
    let parameters: [Parameter<'_>; 1] = [(&oid, Type::OID)];
    let about = |sql| {
        let parameters = &parameters;
        answers.rows(Query { sql, parameters })
    };
    let answered = async {
        tokio::try_join!(
            about(include_str!("../sql/browse_relation.sql")),
            about(include_str!("../sql/browse_columns.sql")),
        )
    };
    let (relation, columns) = read.server.wait(answered).await?;
    let relation = relation.first().ok_or(CatalogError::Missing)?;
    Ok(Table {
        columns: columns.iter().map(column).collect::<Result<_, _>>()?,
        key: relation.try_get(2)?,
        place: place(relation)?,
    })
}

fn place(relation: &Row) -> Result<Place, CatalogError> {
    let has_parts: bool = relation.try_get(0)?;
    let has_places: bool = relation.try_get(1)?;
    Ok(match (has_places, has_parts) {
        (false, _) => Place::Nowhere,
        (true, false) => Place::InTable,
        (true, true) => Place::InTableAndPart,
    })
}

fn column(row: &Row) -> Result<TableColumn, CatalogError> {
    Ok(TableColumn {
        name: row.try_get(0)?,
        type_oid: row.try_get(1)?,
        nullable: row.try_get(2)?,
        operators: row.try_get(3)?,
    })
}
