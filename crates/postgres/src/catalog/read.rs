use std::{
    pin::pin,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use futures_util::TryStreamExt;
use tokio::time::{Instant, timeout_at};
use tokio_postgres::{
    Row, Transaction,
    types::{ToSql, Type},
};

use crate::{
    connection::{Connection, Link},
    error::PostgresError,
};

/// For one call, which may send several queries.
pub(super) const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Names, comments and cells can be as long as whoever made them liked.
pub(super) const MAX_ANSWER_BYTES: u64 = 64 * 1024 * 1024;

/// Which names the server finds without a schema, and so prints without one.
#[derive(Clone, Copy)]
pub(super) enum SearchPath {
    AsConnected,
    /// The user's, behind the server's own names. Queries must also compare equal types
    /// only, because an operator someone made for two different types would win.
    CatalogFirst,
    /// Prints every other name with its schema.
    CatalogOnly,
}

impl SearchPath {
    fn statement(self) -> Option<&'static str> {
        match self {
            Self::AsConnected => None,
            Self::CatalogFirst => Some(
                "select pg_catalog.set_config('search_path', case \
                 when pg_catalog.current_setting('search_path') operator(pg_catalog.=) '' then 'pg_catalog' \
                 else pg_catalog.concat('pg_catalog, ', pg_catalog.current_setting('search_path')) end, true)",
            ),
            Self::CatalogOnly => Some("set local search_path to pg_catalog"),
        }
    }
}

/// A read-only transaction, rolled back when dropped.
pub(super) struct ReadOnly<'a> {
    pub answers: Answers<'a>,
    pub server: Server<'a>,
}

impl<'a> ReadOnly<'a> {
    pub(super) async fn begin(
        connection: &'a mut Connection,
        path: SearchPath,
    ) -> Result<Self, PostgresError> {
        let Connection { client, link, .. } = connection;
        let mut server = Server {
            link,
            deadline: Instant::now() + TIME_LIMIT,
        };
        let begin = client.build_transaction().read_only(true).start();
        let transaction = server.wait(begin).await?;
        let answers = Answers {
            transaction,
            bytes_left: MAX_ANSWER_BYTES.into(),
        };
        let mut read = Self { answers, server };
        read.search(path).await?;
        Ok(read)
    }

    pub(super) async fn search(&mut self, path: SearchPath) -> Result<(), PostgresError> {
        let Some(statement) = path.statement() else {
            return Ok(());
        };
        self.server
            .wait(self.answers.transaction.batch_execute(statement))
            .await
    }

    pub(super) async fn rows(&mut self, query: Query<'_>) -> Result<Vec<Row>, PostgresError> {
        self.server.wait(self.answers.rows(query)).await
    }
}

/// Waits for the server, but not for ever. Whoever owns the connection must stop what is late.
pub(super) struct Server<'a> {
    link: &'a mut Link,
    deadline: Instant,
}

impl Server<'_> {
    pub(super) async fn wait<T, E>(
        &mut self,
        work: impl Future<Output = Result<T, E>>,
    ) -> Result<T, PostgresError>
    where
        PostgresError: From<E>,
    {
        let work = pin!(work);
        let ended = timeout_at(self.deadline, self.link.discard_notices_during(work)).await;
        Ok(ended.or(Err(PostgresError::TimedOut))??)
    }
}

pub(super) type Parameter<'a> = (&'a (dyn ToSql + Sync), Type);

#[derive(Clone, Copy)]
pub(super) struct Query<'a> {
    pub sql: &'static str,
    pub parameters: &'a [Parameter<'a>],
}

pub(super) struct Answers<'a> {
    pub transaction: Transaction<'a>,
    /// Shared by queries that are on their way at once.
    bytes_left: AtomicU64,
}

impl Answers<'_> {
    /// One round trip, so several of these can be on their way at once.
    pub(super) async fn rows(&self, query: Query<'_>) -> Result<Vec<Row>, PostgresError> {
        let parameters = query
            .parameters
            .iter()
            .map(|(value, ty)| (*value, ty.clone()));
        let client = self.transaction.client();
        let mut answer = pin!(client.query_typed_raw(query.sql, parameters).await?);
        let mut rows = Vec::new();
        while let Some(row) = answer.try_next().await? {
            self.spend(row.raw_size_bytes())?;
            rows.push(row);
        }
        Ok(rows)
    }

    fn spend(&self, bytes: usize) -> Result<(), PostgresError> {
        let bytes = u64::try_from(bytes).or(Err(PostgresError::AnswerTooLarge))?;
        self.bytes_left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(bytes)
            })
            .or(Err(PostgresError::AnswerTooLarge))?;
        Ok(())
    }
}
