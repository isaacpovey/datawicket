use std::{error::Error, io, time::Duration};

use datawicket_core::engine::{EngineError, Refusal, Stop};
use tokio_postgres::{
    Config,
    error::{DbError, ErrorPosition, Severity, SqlState},
};

/// What RDS Proxy says about them does not tell where they come from.
const OPTIONS_HINT: &str = "The server may not support a search path or other start-up options. \
                            If so, paste the connection's URL again without search_path and options.";

#[derive(Debug, thiserror::Error)]
pub(crate) enum PostgresError {
    #[error(transparent)]
    Server(#[from] tokio_postgres::Error),
    /// By this side. Nobody asked the server to stop, so it may still be at work.
    #[error("cancelled")]
    Cancelled,
    /// By this side, like `Cancelled`.
    #[error("the time limit ran out")]
    TimedOut,
    #[error("the server confirmed that it stopped")]
    Stopped(Stop),
    /// The statement is over, and what it changed is still there in the user's own transaction.
    #[error("stopped in an open transaction")]
    LeftInTransaction(Stop),
    #[error("the connection stopped answering")]
    Unresponsive,
    #[error("the server did not confirm that it stopped")]
    StopUnconfirmed(Stop),
    #[error("a read-only run while this tab has an open transaction")]
    OpenTransaction,
    #[error("parameters such as $1")]
    Parameters,
    #[error("the server lost the query's portal")]
    MissingPortal,
    #[error("SQL that cannot be written again")]
    NotRebuilt,
    #[error("{0}")]
    NotEditable(&'static str),
    #[error("an answer that large")]
    AnswerTooLarge,
    #[error("the row is not what it was")]
    Conflict {
        /// Its place in the request.
        edit: usize,
    },
    #[error(transparent)]
    Refused(#[from] Refusal),
}

/// For queries the user did not write. The time limit was given to the server as
/// `statement_timeout`.
pub(crate) fn during_own_query(error: &PostgresError, time_limit: Duration) -> EngineError {
    if let PostgresError::Server(error) = error
        && error.code() == Some(&SqlState::QUERY_CANCELED)
    {
        return EngineError::TimedOut(time_limit);
    }
    let error = error.during(&Attempt {
        source: "",
        start: 0,
        time_limit,
    });
    let EngineError::Query { message, code, .. } = error else {
        return error;
    };
    EngineError::Query {
        message,
        code,
        position: None,
    }
}

/// Where and when a statement ran, to make sense of what the server says about it.
pub(crate) struct Attempt<'a> {
    pub source: &'a str,
    /// Byte offset of `source` in the text the user ran.
    pub start: usize,
    pub time_limit: Duration,
}

impl PostgresError {
    /// After a failure that did not come from the server, nobody knows what it will say next.
    pub(crate) fn leaves_connection_usable(&self) -> bool {
        match self {
            Self::Server(error) => error.as_db_error().is_some_and(|error| !is_fatal(error)),
            Self::Cancelled
            | Self::TimedOut
            | Self::Stopped(_)
            | Self::LeftInTransaction(_)
            | Self::OpenTransaction
            | Self::Parameters
            | Self::AnswerTooLarge
            | Self::NotRebuilt
            | Self::NotEditable(_)
            | Self::Conflict { .. }
            | Self::Refused(_) => true,
            Self::Unresponsive | Self::StopUnconfirmed(_) | Self::MissingPortal => false,
        }
    }

    /// Whether a statement that ended like this was rolled back or never ran.
    pub(crate) fn undoes_statement(&self) -> bool {
        matches!(self, Self::Cancelled | Self::TimedOut | Self::Stopped(_))
    }

    /// For a statement in a transaction that the user opened, once the server has answered.
    pub(crate) fn left_in_transaction(self, time_limit: Duration) -> Self {
        let stop = match &self {
            Self::Cancelled => Stop::Cancelled,
            Self::TimedOut => Stop::TimedOut(time_limit),
            Self::Server(_)
            | Self::Stopped(_)
            | Self::LeftInTransaction(_)
            | Self::Unresponsive
            | Self::StopUnconfirmed(_)
            | Self::OpenTransaction
            | Self::Parameters
            | Self::MissingPortal
            | Self::NotRebuilt
            | Self::NotEditable(_)
            | Self::AnswerTooLarge
            | Self::Conflict { .. }
            | Self::Refused(_) => return self,
        };
        Self::LeftInTransaction(stop)
    }

    pub(crate) fn during(&self, attempt: &Attempt<'_>) -> EngineError {
        match self {
            Self::Server(error) => match error.as_db_error() {
                Some(refusal) => during_statement(refusal, attempt),
                None => broken_connection(error),
            },
            Self::Cancelled
            | Self::Stopped(Stop::Cancelled)
            | Self::LeftInTransaction(Stop::Cancelled) => EngineError::Cancelled,
            Self::TimedOut => EngineError::TimedOut(attempt.time_limit),
            Self::Stopped(Stop::TimedOut(limit))
            | Self::LeftInTransaction(Stop::TimedOut(limit)) => EngineError::TimedOut(*limit),
            Self::Unresponsive => EngineError::Lost,
            Self::StopUnconfirmed(stop) => EngineError::StopUnconfirmed(*stop),
            Self::OpenTransaction
            | Self::Parameters
            | Self::AnswerTooLarge
            | Self::NotRebuilt
            | Self::NotEditable(_) => EngineError::Unsupported(self.to_string()),
            Self::Conflict { edit } => EngineError::EditConflict { edit: *edit },
            Self::Refused(refusal) => EngineError::Refused(refusal.clone()),
            Self::MissingPortal => EngineError::Driver(self.to_string()),
        }
    }
}

fn during_statement(error: &DbError, attempt: &Attempt<'_>) -> EngineError {
    if is_fatal(error) {
        return EngineError::Lost;
    }
    EngineError::Query {
        message: error.message().to_owned(),
        code: Some(error.code().code().to_owned()),
        position: byte_position(error, attempt),
    }
}

fn is_fatal(error: &DbError) -> bool {
    matches!(
        error.parsed_severity(),
        Some(Severity::Fatal | Severity::Panic)
    )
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

/// Until the server has accepted the connection.
pub(crate) fn while_starting_up(
    error: &tokio_postgres::Error,
    (host, config): (&str, &Config),
) -> EngineError {
    let refusal = error.as_db_error().filter(|refusal| {
        *refusal.code() == SqlState::FEATURE_NOT_SUPPORTED && config.get_options().is_some()
    });
    match refusal {
        Some(refusal) => EngineError::Query {
            message: format!(
                "{}. {OPTIONS_HINT}",
                refusal.message().trim_end_matches('.')
            ),
            code: Some(refusal.code().code().to_owned()),
            position: None,
        },
        None => while_connecting(error, host),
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
