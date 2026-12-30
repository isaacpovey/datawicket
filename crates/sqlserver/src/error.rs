use std::time::Duration;

use datawicket_core::engine::{EngineError, Refusal, Stop};
use mssql_tds::error::{Error, SqlErrorInfo};

use crate::sql::tokens;

/// From here on the server ends the connection.
const FATAL_CLASS: i32 = 20;
const SIGN_IN_FAILED: u32 = 18456;

#[derive(Debug, thiserror::Error)]
pub(crate) enum SqlServerError {
    #[error(transparent)]
    Server(Box<Error>),
    /// By this side. Nobody asked the server to stop, so it may still be at work.
    #[error("cancelled")]
    Cancelled,
    /// By this side, like `Cancelled`.
    #[error("the time limit ran out")]
    TimedOut,
    #[error("the server confirmed that it stopped")]
    Stopped(Stop),
    #[error("the server did not confirm that it stopped")]
    StopUnconfirmed(Stop),
    #[error("the connection was lost")]
    Lost,
    /// Only the connection of one tab goes. The others keep theirs.
    #[error(
        "Looking up the names in a statement took too long, so it was not run. This tab gets a \
         new server connection. An open transaction and temporary tables are gone."
    )]
    LookUpTooSlow,
    #[error("a read-only run while this tab has an open transaction")]
    OpenTransaction,
    #[error(
        "the server rolled back the open transaction, because this query was left before its \
         last row while xact_abort is on"
    )]
    RolledBack,
    #[error("{0}")]
    NotEditable(&'static str),
    #[error("an answer that large")]
    AnswerTooLarge,
    #[error("the server answered in a way that was not expected")]
    UnexpectedAnswer,
    #[error("the row is not what it was")]
    Conflict {
        /// Its place in the request.
        edit: usize,
    },
    #[error(transparent)]
    Refused(#[from] Refusal),
}

impl From<Error> for SqlServerError {
    fn from(error: Error) -> Self {
        Self::Server(Box::new(error))
    }
}

/// Where and when a statement ran, to make sense of what the server says about it.
pub(crate) struct Attempt<'a> {
    pub source: &'a str,
    /// Byte offset of `source` in the text the user ran.
    pub start: usize,
    pub time_limit: Duration,
}

/// For queries the user did not write.
pub(crate) fn during_own_query(error: &SqlServerError, time_limit: Duration) -> EngineError {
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

impl SqlServerError {
    /// Of the first error, where the server gave a number.
    pub(crate) fn number(&self) -> Option<u32> {
        let Self::Server(error) = self else {
            return None;
        };
        refusals(error).first().map(|refusal| refusal.number)
    }

    pub(crate) fn during(&self, attempt: &Attempt<'_>) -> EngineError {
        match self {
            Self::Server(error) => match refusals(error) {
                [] => broken_connection(error),
                refusals if refusals.iter().any(is_fatal) => EngineError::Lost,
                refusals => during_statement(refusals, attempt),
            },
            Self::Cancelled | Self::Stopped(Stop::Cancelled) => EngineError::Cancelled,
            Self::TimedOut => EngineError::TimedOut(attempt.time_limit),
            Self::Stopped(Stop::TimedOut(limit)) => EngineError::TimedOut(*limit),
            Self::StopUnconfirmed(stop) => EngineError::StopUnconfirmed(*stop),
            Self::Lost => EngineError::Lost,
            Self::LookUpTooSlow => EngineError::Query {
                message: self.to_string(),
                code: None,
                position: None,
            },
            Self::OpenTransaction
            | Self::RolledBack
            | Self::NotEditable(_)
            | Self::AnswerTooLarge => EngineError::Unsupported(self.to_string()),
            Self::Conflict { edit } => EngineError::EditConflict { edit: *edit },
            Self::Refused(refusal) => EngineError::Refused(refusal.clone()),
            Self::UnexpectedAnswer => EngineError::Driver(self.to_string()),
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other error comes from this side of the connection"
)]
fn refusals(error: &Error) -> &[SqlErrorInfo] {
    match error {
        Error::SqlServerError { diagnostics } => &diagnostics.errors,
        _ => &[],
    }
}

fn is_fatal(refusal: &SqlErrorInfo) -> bool {
    refusal.class >= FATAL_CLASS
}

fn during_statement(refusals: &[SqlErrorInfo], attempt: &Attempt<'_>) -> EngineError {
    let messages: Vec<_> = refusals
        .iter()
        .map(|refusal| refusal.message.as_str())
        .collect();
    let first = refusals.first();
    EngineError::Query {
        message: messages.join("\n"),
        code: first.map(|refusal| refusal.number.to_string()),
        position: first.and_then(|refusal| position(refusal, attempt)),
    }
}

/// The server only says which line it means, and often quotes a word on it.
fn position(refusal: &SqlErrorInfo, attempt: &Attempt<'_>) -> Option<usize> {
    let is_elsewhere = refusal
        .proc_name
        .as_ref()
        .is_some_and(|name| !name.is_empty());
    if is_elsewhere {
        return None;
    }
    let line = usize::try_from(refusal.line_number?).ok()?.checked_sub(1)?;
    let lines = attempt.source.split_inclusive('\n');
    let start: usize = lines.take(line).map(str::len).sum();
    // The line is often only the one where the statement starts.
    let rest = attempt.source.get(start..)?;
    let quoted = refusal.message.split('\'').nth(1).unwrap_or_default();
    let tokens = tokens(rest);
    let named = tokens.iter().find(|token| {
        let text = token.text(rest);
        !quoted.is_empty() && text.trim_matches(['[', ']', '"']) == quoted
    });
    let place = named.or(tokens.first())?.range.start;
    Some(attempt.start + start + place)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the driver has many errors that only a bug can cause"
)]
fn broken_connection(error: &Error) -> EngineError {
    match error {
        Error::Io(_) | Error::ConnectionClosed(_) | Error::ConnectionError(_) => EngineError::Lost,
        _ => EngineError::Driver(error.to_string()),
    }
}

/// Until the server has accepted the sign-in.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the driver has many errors that only a bug can cause"
)]
pub(crate) fn while_connecting(error: &Error, host: &str) -> EngineError {
    let host = host.to_owned();
    match error {
        Error::SqlServerError { diagnostics } => {
            let is_sign_in = |refusal: &SqlErrorInfo| refusal.number == SIGN_IN_FAILED;
            match diagnostics.errors.iter().any(is_sign_in) {
                true => EngineError::SignInRefused,
                false => during_statement(
                    &diagnostics.errors,
                    &Attempt {
                        source: "",
                        start: 0,
                        time_limit: Duration::ZERO,
                    },
                ),
            }
        }
        Error::TlsHandshakeError { .. }
        | Error::TlsError(_)
        | Error::CertificateMismatch
        | Error::CertificateExpired => EngineError::Certificate { host },
        Error::Io(_)
        | Error::ConnectionError(_)
        | Error::ConnectionClosed(_)
        | Error::TimeoutError(_) => EngineError::Unreachable { host },
        // The path of a certificate is not for agents to read.
        Error::CertificateNotFound { .. } | Error::InvalidCertificateFormat { .. } => {
            EngineError::Unsupported("a certificate file that cannot be read".to_owned())
        }
        _ => EngineError::Driver(error.to_string()),
    }
}
