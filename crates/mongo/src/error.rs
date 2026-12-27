use std::{
    error::Error,
    io,
    sync::{Mutex, MutexGuard, PoisonError},
};

use datawicket_core::engine::EngineError;
use mongodb::{
    error::{ErrorKind, SYSTEM_OVERLOADED_ERROR},
    event::sdam::SdamEvent,
};

/// The driver reports most failures as "no server found in time", so the reasons are collected
/// on the side.
pub(crate) struct Failures {
    /// The names the user knows the servers by, never the address of a tunnel.
    host: String,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    aws: Option<EngineError>,
    certificate: bool,
    sessions: bool,
}

impl Failures {
    pub(crate) fn of(host: String) -> Self {
        Self {
            host,
            seen: Mutex::default(),
        }
    }

    pub(crate) fn keep_aws_failure(&self, error: EngineError) {
        self.seen().aws = Some(error);
    }

    pub(crate) fn watch(&self, event: &SdamEvent) {
        if let SdamEvent::ServerHeartbeatSucceeded(heartbeat) = event {
            let mut seen = self.seen();
            seen.certificate = false;
            seen.sessions = heartbeat.reply.contains_key("logicalSessionTimeoutMinutes");
        }
        if let SdamEvent::ServerHeartbeatFailed(event) = event
            && is_certificate(&event.failure)
        {
            self.seen().certificate = true;
        }
    }

    pub(crate) fn supports_sessions(&self) -> bool {
        self.seen().sessions
    }

    pub(crate) fn unreachable(&self) -> EngineError {
        let host = self.host.clone();
        match self.seen().certificate {
            true => EngineError::Certificate { host },
            false => EngineError::Unreachable { host },
        }
    }

    /// For a command that may have reached the server, which may have done it then.
    pub(crate) fn explain_command(&self, error: &mongodb::error::Error) -> EngineError {
        match may_have_been_sent(error) {
            true => EngineError::Lost,
            false => self.explain(error),
        }
    }

    /// The driver's own words may hold host names, so they are never passed on.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the driver's list of kinds is open, and the rest mean the same to the user"
    )]
    pub(crate) fn explain(&self, error: &mongodb::error::Error) -> EngineError {
        match &*error.kind {
            ErrorKind::Authentication { .. } => {
                self.seen().aws.take().unwrap_or(EngineError::SignInRefused)
            }
            ErrorKind::Command(refusal) => EngineError::Query {
                message: refusal.message.clone(),
                code: Some(refusal.code_name.clone()),
                position: None,
            },
            ErrorKind::Shutdown => EngineError::Lost,
            ErrorKind::Io(_) if is_certificate(error) => EngineError::Certificate {
                host: self.host.clone(),
            },
            ErrorKind::Io(_)
            | ErrorKind::DnsResolve { .. }
            | ErrorKind::ServerSelection { .. }
            | ErrorKind::ConnectionPoolCleared { .. } => self.unreachable(),
            ErrorKind::InvalidTlsConfig { .. } => {
                EngineError::Driver("the certificate file cannot be used".to_owned())
            }
            ErrorKind::InvalidArgument { .. } => {
                EngineError::Driver("the driver does not accept these options together".to_owned())
            }
            _ => malformed_answer(),
        }
    }

    /// Nothing in here can be left half changed by a panic.
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn malformed_answer() -> EngineError {
    EngineError::Driver("the server gave an answer the driver cannot use".to_owned())
}

/// Whether the connection broke, and not clearly before the command was on it. The driver marks
/// most of what goes wrong while it connects, but not a sign-in, nor that connecting took too long,
/// nor which commands a cleared pool cut off.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the driver's list of kinds is open, and all others are answers or come before sending"
)]
fn may_have_been_sent(error: &mongodb::error::Error) -> bool {
    match &*error.kind {
        ErrorKind::Io(_) => {
            !error.contains_label(SYSTEM_OVERLOADED_ERROR) && !is_certificate(error)
        }
        ErrorKind::ConnectionPoolCleared { .. } => true,
        _ => false,
    }
}

fn is_certificate(error: &mongodb::error::Error) -> bool {
    let ErrorKind::Io(error) = &*error.kind else {
        return false;
    };
    matches!(
        find::<rustls::Error>(error.as_ref()),
        Some(rustls::Error::InvalidCertificate(_))
    )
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
