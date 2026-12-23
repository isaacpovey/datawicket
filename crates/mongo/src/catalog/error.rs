use datawicket_core::engine::{EngineError, Refusal};
use mongodb::error::ErrorKind;

use super::{browse::FilterError, read::TIME_LIMIT};
use crate::{
    error::{Failures, malformed_answer},
    value::ValueError,
};

/// What the server calls running past `maxTimeMS`.
const MAX_TIME_EXPIRED: i32 = 50;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CatalogError {
    #[error("the server did not answer the command")]
    Server(#[source] mongodb::error::Error),
    #[error("the server took too long")]
    TimedOut,
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("the server gave an answer that makes no sense")]
    Malformed,
    #[error("reading a catalog this large")]
    AnswerTooLarge,
    #[error("this collection does not exist")]
    Missing,
    #[error("describing anything but a collection or a view")]
    NotDescribed,
    #[error(transparent)]
    Filter(#[from] FilterError),
    #[error(transparent)]
    Value(#[from] ValueError),
    #[error("sorting by a field whose name is empty, has a dot or starts with $")]
    NotSortable,
    #[error("this page does not follow from the last one")]
    WrongPageKey,
    #[error("more documents from a view or time series, where nothing tells them apart")]
    NothingToPageBy,
}

impl From<mongodb::error::Error> for CatalogError {
    fn from(error: mongodb::error::Error) -> Self {
        let is_late = matches!(
            &*error.kind,
            ErrorKind::Command(refusal) if refusal.code == MAX_TIME_EXPIRED
        );
        match is_late {
            true => Self::TimedOut,
            false => Self::Server(error),
        }
    }
}

impl CatalogError {
    pub(crate) fn explain(self, failures: &Failures) -> EngineError {
        match self {
            Self::Server(error) => failures.explain(&error),
            Self::TimedOut => EngineError::TimedOut(TIME_LIMIT),
            Self::Refused(refusal) => refusal.into(),
            Self::Malformed => malformed_answer(),
            Self::Missing => EngineError::Query {
                message: self.to_string(),
                code: Some("NamespaceNotFound".to_owned()),
                position: None,
            },
            Self::Filter(error) => error.into(),
            Self::AnswerTooLarge
            | Self::NotDescribed
            | Self::Value(_)
            | Self::NotSortable
            | Self::WrongPageKey
            | Self::NothingToPageBy => EngineError::Unsupported(self.to_string()),
        }
    }
}

/// `None` when the server refused or ran out of time, for what a user may lack the right to see.
pub(super) fn if_available<T>(answer: Result<T, CatalogError>) -> Result<Option<T>, CatalogError> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(CatalogError::TimedOut) => Ok(None),
        Err(CatalogError::Server(error)) if matches!(*error.kind, ErrorKind::Command(_)) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
