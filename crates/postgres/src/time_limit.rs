use std::time::Duration;

use tokio_postgres::{Client, types::Type};

/// `set` takes no parameters.
const LIMIT_STATEMENTS: &str = "select pg_catalog.set_config('statement_timeout', $1, true)";

/// The server stops each statement in the rest of the transaction after this long.
pub(crate) async fn limit_statements(
    client: &Client,
    limit: Duration,
) -> Result<(), tokio_postgres::Error> {
    // Zero would mean no limit.
    let milliseconds = limit.as_millis().max(1).to_string();
    client
        .query_typed(LIMIT_STATEMENTS, &[(&milliseconds, Type::TEXT)])
        .await?;
    Ok(())
}
