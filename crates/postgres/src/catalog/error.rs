use datawicket_core::engine::EngineError;
use tokio_postgres::error::SqlState;

use super::read::TIME_LIMIT;
use crate::error::{PostgresError, during_own_query};

#[derive(Debug, thiserror::Error)]
pub(crate) enum CatalogError {
    #[error(transparent)]
    Postgres(#[from] PostgresError),
    #[error(
        "nothing was read, because a view, a type or the filter here may run code that does \
         more than read. A query in a tab can still run it"
    )]
    MayChange,
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("this object does not exist")]
    Missing,
    #[error("describing anything but a table or a view")]
    NotDescribed,
    #[error("{0}")]
    FilterSyntax(#[from] pg_query::Error),
    #[error("a filter is a single condition, without parameters such as $1")]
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

impl CatalogError {
    /// Whether the call that failed has nothing left to do on the server.
    pub(crate) fn leaves_server_idle(&self) -> bool {
        match self {
            Self::Postgres(error) => {
                matches!(error, PostgresError::Server(_)) && error.leaves_connection_usable()
            }
            // Such as a preview or an edit that failed. Whatever it left behind ends with it.
            Self::Engine(_) => false,
            Self::MayChange
            | Self::Missing
            | Self::NotDescribed
            | Self::FilterSyntax(_)
            | Self::NotOneCondition
            | Self::FilterTooLong
            | Self::NotFilterable
            | Self::NotSortable
            | Self::WrongPageKey
            | Self::NothingToPageBy
            | Self::RowTooLarge => true,
        }
    }
}

impl From<tokio_postgres::Error> for CatalogError {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Postgres(error.into())
    }
}

impl From<CatalogError> for EngineError {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::Postgres(error) => during_own_query(&error, TIME_LIMIT),
            CatalogError::Engine(error) => error,
            CatalogError::MayChange => {
                as_the_server_would(&error, &SqlState::READ_ONLY_SQL_TRANSACTION)
            }
            CatalogError::Missing => as_the_server_would(&error, &SqlState::UNDEFINED_TABLE),
            CatalogError::FilterSyntax(_) | CatalogError::NotOneCondition => {
                as_the_server_would(&error, &SqlState::SYNTAX_ERROR)
            }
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

fn as_the_server_would(error: &CatalogError, state: &SqlState) -> EngineError {
    EngineError::Query {
        message: error.to_string(),
        code: Some(state.code().to_owned()),
        position: None,
    }
}
