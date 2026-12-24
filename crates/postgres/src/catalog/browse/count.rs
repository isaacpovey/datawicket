use datawicket_core::browse::CountRequest;

use super::{Browse, filter::Filter, statement::count};
use crate::{
    catalog::{
        error::CatalogError,
        object::names,
        read::{ReadOnly, SearchPath},
    },
    connection::Connection,
};

impl Browse<'_> {
    pub(crate) async fn count(&self, request: &CountRequest) -> Result<u64, CatalogError> {
        let filter = request.filter.as_deref().map(Filter::parse).transpose()?;
        let [_, schema, table] = names(&request.object)?;
        let sql = count((schema, table), filter.as_ref());
        self.in_time(async |connection| {
            let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
            read.find_relation(&request.object).await?;
            drop(read);
            self.counted(connection, &sql).await
        })
        .await
    }

    async fn counted(&self, connection: &mut Connection, sql: &str) -> Result<u64, CatalogError> {
        let mut read = ReadOnly::begin(connection, SearchPath::AsConnected).await?;
        self.admit(sql, &mut read).await?;
        let client = read.answers.transaction.client();
        let row = read.server.wait(client.query_one(sql, &[])).await?;
        let rows: i64 = row.try_get(0)?;
        Ok(rows.unsigned_abs())
    }
}
