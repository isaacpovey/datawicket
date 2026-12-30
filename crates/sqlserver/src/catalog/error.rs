use datawicket_core::engine::EngineError;

use super::TIME_LIMIT;
use crate::error::{SqlServerError, during_own_query};

/// What the server says about a syntax error.
const SYNTAX_ERROR: u32 = 102;
/// What the server says about a table that is not there.
const NO_SUCH_OBJECT: u32 = 208;
/// What the server says about a change in a database that only reads.
const READ_ONLY: u32 = 3906;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CatalogError {
    #[error(transparent)]
    SqlServer(#[from] SqlServerError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error(
        "nothing was read, because a view or the filter here may run code that does more than \
         read. A query in a tab can still run it"
    )]
    MayChange,
    #[error("this object does not exist")]
    Missing,
    #[error("describing anything but a table or a view")]
    NotDescribed,
    #[error("a filter is a single condition, without variables such as @p1")]
    NotOneCondition,
    #[error("a filter that long")]
    FilterTooLong,
    #[error("a filter on a part of a column, on its type or on nothing")]
    NotFilterable,
    #[error("sorting by a column that is not there, or that has no order")]
    NotSortable,
    #[error("this page does not follow from the last one")]
    WrongPageKey,
    #[error("more rows from a view or table where nothing tells rows apart")]
    NothingToPageBy,
    #[error("showing a row that large")]
    RowTooLarge,
}

impl From<CatalogError> for EngineError {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::SqlServer(error) => during_own_query(&error, TIME_LIMIT),
            CatalogError::Engine(error) => error,
            CatalogError::MayChange => as_the_server_would(&error, READ_ONLY),
            CatalogError::Missing => as_the_server_would(&error, NO_SUCH_OBJECT),
            CatalogError::NotOneCondition => as_the_server_would(&error, SYNTAX_ERROR),
            CatalogError::NotDescribed
            | CatalogError::FilterTooLong
            | CatalogError::NotFilterable
            | CatalogError::NotSortable
            | CatalogError::WrongPageKey
            | CatalogError::NothingToPageBy
            | CatalogError::RowTooLarge => Self::Unsupported(error.to_string()),
        }
    }
}

fn as_the_server_would(error: &CatalogError, number: u32) -> EngineError {
    EngineError::Query {
        message: error.to_string(),
        code: Some(number.to_string()),
        position: None,
    }
}
