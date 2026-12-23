use std::{error::Error, io, time::Duration};

use datawicket_core::engine::EngineError;
use tokio_postgres::error::{DbError, ErrorPosition, Severity, SqlState};

#[derive(Debug, thiserror::Error)]
pub(crate) enum PostgresError {
    #[error(transparent)]
    Server(#[from] tokio_postgres::Error),
    #[error("cancelled")]
    Cancelled,
    #[error("the connection stopped answering")]
    Unresponsive,
    #[error("a read-only run while this tab has an open transaction")]
    OpenTransaction,
    #[error("parameters such as $1")]
    Parameters,
    #[error("the server lost the query's portal")]
    MissingPortal,
}

/// Where and when a statement ran, to make sense of what the server says about it.
pub(crate) struct Attempt<'a> {
    pub source: &'a str,
    /// Byte offset of `source` in the text the user ran.
    pub start: usize,
    pub took: Duration,
    pub time_limit: Duration,
}

impl PostgresError {
    pub(crate) fn during(&self, attempt: &Attempt<'_>) -> EngineError {
        match self {
            Self::Server(error) => match error.as_db_error() {
                Some(refusal) => during_statement(refusal, attempt),
                None => broken_connection(error),
            },
            Self::Cancelled => EngineError::Cancelled,
            Self::Unresponsive => EngineError::Lost,
            Self::OpenTransaction | Self::Parameters => EngineError::Unsupported(self.to_string()),
            Self::MissingPortal => EngineError::Driver(self.to_string()),
        }
    }
}

fn during_statement(error: &DbError, attempt: &Attempt<'_>) -> EngineError {
    match error.parsed_severity() {
        Some(Severity::Fatal | Severity::Panic) => EngineError::Lost,
        // An administrator's cancel has the same code, but usually comes sooner than the limit.
        _ if *error.code() == SqlState::QUERY_CANCELED && attempt.took >= attempt.time_limit => {
            EngineError::TimedOut(attempt.time_limit)
        }
        _ => EngineError::Query {
            message: error.message().to_owned(),
            code: Some(error.code().code().to_owned()),
            position: byte_position(error, attempt),
        },
    }
}

fn byte_position(error: &DbError, attempt: &Attempt<'_>) -> Option<usize> {
    let ErrorPosition::Original(character) = error.position()? else {
        return None;
    };
    let index = usize::try_from(*character).ok()?.checked_sub(1)?;
    let offset = attempt
        .source
        .char_indices()
        .nth(index)
        .map_or(attempt.source.len(), |(offset, _)| offset);
    Some(attempt.start + offset)
}

fn broken_connection(error: &tokio_postgres::Error) -> EngineError {
    match find::<io::Error>(error) {
        Some(_) => EngineError::Lost,
        None if error.is_closed() => EngineError::Lost,
        None => EngineError::Driver(with_cause(error)),
    }
}

pub(crate) fn while_connecting(error: &tokio_postgres::Error, host: &str) -> EngineError {
    if let Some(refusal) = error.as_db_error() {
        return match *refusal.code() {
            SqlState::INVALID_PASSWORD | SqlState::INVALID_AUTHORIZATION_SPECIFICATION => {
                EngineError::SignInRefused
            }
            _ => EngineError::Query {
                message: refusal.message().to_owned(),
                code: Some(refusal.code().code().to_owned()),
                position: None,
            },
        };
    }
    let host = host.to_owned();
    match (find::<rustls::Error>(error), find::<io::Error>(error)) {
        (Some(rustls::Error::InvalidCertificate(_)), _) => EngineError::Certificate { host },
        (None, Some(_)) => EngineError::Unreachable { host },
        _ => EngineError::Driver(with_cause(error)),
    }
}

fn find<'a, E: Error + 'static>(error: &'a (dyn Error + 'static)) -> Option<&'a E> {
    let wrapped = error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::get_ref)
        .and_then(|inner| find::<E>(inner));
    error
        .downcast_ref::<E>()
        .or(wrapped)
        .or_else(|| error.source().and_then(find::<E>))
}

fn with_cause(error: &tokio_postgres::Error) -> String {
    match error.source() {
        Some(cause) => format!("{error}: {cause}"),
        None => error.to_string(),
    }
}
