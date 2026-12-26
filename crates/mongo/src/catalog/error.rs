use std::fmt;

use datawicket_core::engine::{EngineError, Refusal};
use mongodb::error::ErrorKind;

use super::{browse::FilterError, read::TIME_LIMIT};
use crate::{
    error::{Failures, malformed_answer},
    value::ValueError,
};

/// What the server calls running past `maxTimeMS`.
const MAX_TIME_EXPIRED: i32 = 50;
const NOT_OFFERED: [i32; 8] = [
    13,    // Unauthorized
    59,    // CommandNotFound
    115,   // CommandNotSupported
    323,   // APIStrictError
    40324, // A stage that the server does not know
    8000,  // AtlasError, for what a small cluster may not use
    303,   // Not supported by Amazon DocumentDB
    304,   // The same, for a stage
];

#[derive(thiserror::Error)]
pub(crate) enum CatalogError {
    #[error("the server did not answer the command")]
    Server(mongodb::error::Error),
    #[error("the connection was closed")]
    Closed,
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
    #[error("the filter has an operator that DataWicket does not know")]
    UnknownOperator,
    #[error(transparent)]
    Value(#[from] ValueError),
    #[error("a filter on a field whose name is empty, has a dot or starts with $, or on nothing")]
    NotFilterable,
    #[error("a filter with this value")]
    NotAFilterValue,
    #[error("sorting by a field whose name is empty, has a dot or starts with $")]
    NotSortable,
    #[error("this page does not follow from the last one")]
    WrongPageKey,
    #[error("more documents from a view or time series, where nothing tells them apart")]
    NothingToPageBy,
}

/// The driver's error quotes what the server said, which can hold values. So nothing that logs
/// this gets to it, also not as the source.
impl fmt::Debug for CatalogError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "CatalogError({self})")
    }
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
            Self::Closed => EngineError::Lost,
            Self::TimedOut => EngineError::TimedOut(TIME_LIMIT),
            Self::Refused(refusal) => refusal.into(),
            Self::Malformed => malformed_answer(),
            Self::Missing => EngineError::Query {
                message: self.to_string(),
                code: Some("NamespaceNotFound".to_owned()),
                position: None,
            },
            Self::Filter(error) => error.into(),
            Self::UnknownOperator => EngineError::Query {
                message: self.to_string(),
                code: None,
                position: None,
            },
            Self::AnswerTooLarge
            | Self::NotDescribed
            | Self::Value(_)
            | Self::NotFilterable
            | Self::NotAFilterValue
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

/// `None` when the server does not have the command or a stage of it, or not for this user.
pub(super) fn if_offered<T>(answer: Result<T, CatalogError>) -> Result<Option<T>, CatalogError> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(CatalogError::Server(error)) if matches!(&*error.kind, ErrorKind::Command(refusal) if NOT_OFFERED.contains(&refusal.code)) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::{error::Error, io};

    use super::*;

    #[test]
    fn what_the_server_said_cannot_be_logged() {
        let quoting = || mongodb::error::Error::from(io::Error::other("first element: 4111 1111"));
        assert!(format!("{:?}", quoting()).contains("4111"));
        let error = CatalogError::from(quoting());
        assert!(!format!("{error:?} {error}").contains("4111"));
        assert!(error.source().is_none());
    }
}
