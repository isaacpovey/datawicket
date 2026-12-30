use datawicket_core::engine::{EngineError, Refusal, Stop};
use datawicket_runtime::ConnectionError;
use datawicket_ui::Severity;
use gpui::SharedString;

use super::{AskError, database::Place, export::ExportError, results::Ending, words::time_taken};

/// The server writes some of this text, and laying out a lot of it would hold up the window.
const MESSAGE_CHARACTERS: usize = 2_000;
const MAY_HAVE_FINISHED: &str =
    "It is not known whether the database finished this. The next run connects again.";

/// Nobody knows whether a transaction was open.
const MAY_BE_GONE: &str = "An open transaction may have been rolled back, and temporary tables and \
    “set” values may be gone.";

/// Why there is no result, in words for the person who asked for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub title: SharedString,
    pub message: SharedString,
    pub severity: Severity,
    /// The AWS profile that has to be signed in to first.
    pub expired_profile: Option<String>,
    /// Whoever reads this knows that a transaction of the tab may be gone.
    pub is_connection_gone: bool,
}

impl Problem {
    pub fn text_changed() -> Self {
        Self::needs_attention(
            "Nothing ran",
            "The text changed before the run started. Run it again.",
        )
    }

    pub fn too_long() -> Self {
        Self::needs_attention(
            "Nothing ran",
            "This text is too long to find the statement under the cursor. Select what to run.",
        )
    }

    pub fn other_connection() -> Self {
        Self::needs_attention(
            "Nothing was exported",
            "These rows came from another connection, or it was changed since. Run it again first.",
        )
    }

    /// With what an earlier `set search_path` left there, the same words could mean other tables.
    pub fn rows_left_behind() -> Self {
        Self::needs_attention(
            "Nothing was exported",
            format!(
                "The server connection that these rows came from is gone. {MAY_BE_GONE} Run it \
                 again first."
            ),
        )
        .after_a_loss()
    }

    /// Because the settings were changed while nothing ran.
    pub fn transaction_left() -> Self {
        Self::needs_attention(
            "The connection was changed",
            format!("This tab gets another server connection now. {MAY_BE_GONE}"),
        )
    }

    pub fn connection_changed() -> Self {
        Self::needs_attention(
            "The run was stopped",
            "The settings of this connection were changed. Look at them before you run it again.",
        )
    }

    pub fn and_transaction_left(self) -> Self {
        self.adding(MAY_BE_GONE)
    }

    pub(super) fn place_changed(place: Place) -> Self {
        let place = place.name().to_lowercase();
        Self::needs_attention(
            "The run was stopped",
            format!(
                "It was started in another {place}. Run it again for the one that is chosen now."
            ),
        )
    }

    /// The tab went to another connection, or its own one was deleted.
    pub fn connection_left() -> Self {
        Self::needs_attention(
            "The run was stopped",
            "It was started on a connection that this tab is no longer on.",
        )
        .may_still_change_data()
    }

    pub fn may_still_change_data(self) -> Self {
        self.adding(
            "If the earlier run was changing data, that may have happened, or may still happen.",
        )
    }

    /// About a run that may have changed data, and the one that waited for its end.
    pub fn next_did_not_start(ending: &Ending) -> Self {
        let before = match ending {
            Ending::Finished(_) => "The one before it finished, and may have changed data.",
            Ending::Cancelled | Ending::Failed(_) => {
                "The one before it did not finish, and some of its changes may have been saved. \
                 Look at the data first."
            }
        };
        let refused = Self::needs_attention("The next run did not start", before)
            .adding("Press Run again if you still want it.");
        match ending {
            // Last, because it can be long.
            Ending::Failed(error) => {
                refused.adding(&format!("Its error: {}", Self::of_run(error).message))
            }
            Ending::Finished(_) | Ending::Cancelled => refused,
        }
    }

    /// Whatever waited was meant for the connection that is gone.
    pub fn and_next_did_not_start(self) -> Self {
        self.adding("The run that waited for it did not start.")
    }

    /// The worker behind the tab stopped without an answer.
    pub fn no_answer() -> Self {
        Self::failed(
            "The run stopped",
            "It is not known whether the database finished it.",
        )
    }

    pub fn not_signed_in((profile, reason): (&str, &str)) -> Self {
        Self {
            expired_profile: Some(profile.to_owned()),
            ..Self::failed("Could not sign in to AWS", sentence(reason))
        }
    }

    pub fn nothing_ran_again() -> Self {
        Self::needs_attention(
            "Nothing ran again",
            "You are signed in to AWS. Press Run when you are ready.",
        )
    }

    fn session_expired(profile: &str) -> Self {
        Self {
            expired_profile: Some(profile.to_owned()),
            ..Self::needs_attention(
                "Your AWS session has expired",
                format!("Sign in to the profile {profile} to go on."),
            )
        }
    }

    pub fn locked_connection() -> Self {
        Self::needs_attention(
            "This connection is read only",
            "To allow writes, edit the connection’s access settings.",
        )
    }

    pub fn of_run(error: &AskError) -> Self {
        let error = match error {
            AskError::Connection(error) => error,
            AskError::Moved => return Self::connection_changed(),
            AskError::NoAnswer => return Self::no_answer(),
        };
        if let Some(profile) = error.expired_profile() {
            return Self::session_expired(profile);
        }
        match error {
            ConnectionError::Engine(error) => of_engine(error),
            ConnectionError::Store(_)
            | ConnectionError::UnknownEngine(_)
            | ConnectionError::Settings(_)
            | ConnectionError::NoPassword
            | ConnectionError::Secrets(_)
            | ConnectionError::Aws(_)
            | ConnectionError::Tunnel(_)
            | ConnectionError::ClosedWhileOpening => {
                Self::failed("Could not connect", sentence(&error.to_string()))
            }
        }
    }

    pub fn of_export(error: &ExportError) -> Self {
        let message = match error {
            ExportError::Run(AskError::Connection(ConnectionError::Engine(
                EngineError::Refused(_),
            ))) => "An export runs this again, and it may change data.".to_owned(),
            ExportError::Run(AskError::Connection(ConnectionError::Engine(
                EngineError::Reconnected,
            ))) => return Self::rows_left_behind(),
            ExportError::Run(error) => return Self::of_run(error).titled("Export failed"),
            ExportError::File(_)
            | ExportError::NoRows
            | ExportError::NoColumn
            | ExportError::RepeatedField
            | ExportError::SeveralResults
            | ExportError::Incomplete => sentence(&error.to_string()),
        };
        Self::failed("Export failed", message)
    }

    fn adding(self, sentence: &str) -> Self {
        Self {
            message: format!("{} {sentence}", self.message).into(),
            ..self
        }
    }

    fn after_a_loss(self) -> Self {
        Self {
            is_connection_gone: true,
            ..self
        }
    }

    fn titled(self, title: &'static str) -> Self {
        Self {
            title: title.into(),
            ..self
        }
    }

    fn failed(title: &'static str, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            severity: Severity::Failed,
            expired_profile: None,
            is_connection_gone: false,
        }
    }

    fn needs_attention(title: &'static str, message: impl Into<SharedString>) -> Self {
        Self {
            severity: Severity::NeedsAttention,
            ..Self::failed(title, message)
        }
    }
}

fn of_engine(error: &EngineError) -> Problem {
    match error {
        EngineError::Refused(Refusal::Denied | Refusal::NeedsApproval(_)) => {
            Problem::needs_attention(
                "This tab is read only",
                "This may change data. Click “Read only” to allow writes in this tab.",
            )
        }
        EngineError::Query { message, code, .. } => {
            let code = code
                .as_deref()
                .map(|code| format!(" ({code})"))
                .unwrap_or_default();
            Problem::failed("The run failed", cut(message) + &code)
        }
        EngineError::AwsSessionExpired { profile } => Problem::session_expired(profile),
        EngineError::Lost => {
            Problem::failed("The connection was lost", MAY_HAVE_FINISHED).after_a_loss()
        }
        EngineError::Reconnected => Problem::needs_attention(
            "Nothing was run",
            format!(
                "This tab has another server connection now. {MAY_BE_GONE} Run it again if it does \
                 not need them."
            ),
        )
        .after_a_loss(),
        EngineError::StopUnconfirmed(stop) => stop_unconfirmed(*stop),
        EngineError::TimedOut(_) => {
            Problem::failed("The run took too long", sentence(&error.to_string()))
        }
        EngineError::Unreachable { .. }
        | EngineError::SignInRefused
        | EngineError::MissingTool(_)
        | EngineError::Certificate { .. } => {
            Problem::failed("Could not connect", sentence(&error.to_string()))
        }
        EngineError::PartlySaved { saved, error } => {
            let reason = of_engine(error).message;
            Problem::failed(
                "Only some changes were saved",
                format!("Saved before the failure: {saved}. {reason}"),
            )
        }
        EngineError::Cancelled
        | EngineError::EditConflict { .. }
        | EngineError::Unsupported(_)
        | EngineError::Driver(_) => Problem::failed("The run failed", sentence(&error.to_string())),
    }
}

fn stop_unconfirmed(stop: Stop) -> Problem {
    let (title, reason) = match stop {
        Stop::Cancelled => (
            "The run was cancelled",
            "The server did not confirm that it stopped.".to_owned(),
        ),
        Stop::TimedOut(limit) => (
            "The run took too long",
            format!(
                "It reached its time limit of {}, and the server did not confirm that it stopped.",
                time_taken(limit)
            ),
        ),
    };
    Problem::failed(title, format!("{reason} {MAY_HAVE_FINISHED}")).after_a_loss()
}

fn cut(text: &str) -> String {
    text.chars().take(MESSAGE_CHARACTERS).collect()
}

/// Error texts start with a small letter and have no full stop, so that they can be joined.
pub fn sentence(text: &str) -> String {
    let text = with_capital(&cut(text));
    if text.is_empty() || text.ends_with(['.', '!', '?']) {
        text
    } else {
        text + "."
    }
}

pub fn with_capital(text: &str) -> String {
    let mut rest = text.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn an_error_becomes_a_sentence() {
        for (text, expected) in [
            ("cannot reach db", "Cannot reach db."),
            ("Done.", "Done."),
            ("é", "É."),
            ("", ""),
        ] {
            assert_eq!(sentence(text), expected);
        }
    }

    #[test]
    fn a_save_that_stopped_halfway_says_how_far_it_came_and_why() {
        let reason = of_engine(&EngineError::EditConflict { edit: 0 });
        let partly = of_engine(&EngineError::PartlySaved {
            saved: 7,
            error: Box::new(EngineError::EditConflict { edit: 0 }),
        });
        assert_ne!(partly.title, reason.title);
        assert!(partly.message.contains('7'));
        assert!(partly.message.ends_with(reason.message.as_str()));
    }

    #[test]
    fn a_stop_that_was_not_confirmed_says_what_asked_for_it() {
        let limit = Duration::from_secs(42);
        let timed_out = of_engine(&EngineError::StopUnconfirmed(Stop::TimedOut(limit)));
        let cancelled = of_engine(&EngineError::StopUnconfirmed(Stop::Cancelled));
        let lost = of_engine(&EngineError::Lost);
        assert!(timed_out.message.contains(&time_taken(limit)));
        assert_ne!(timed_out.title, cancelled.title);
        for stopped in [timed_out, cancelled] {
            assert_ne!(stopped.title, lost.title);
            assert!(stopped.message.ends_with(lost.message.as_str()));
        }
    }

    #[test]
    fn a_long_message_from_the_server_is_cut() {
        let problem = Problem::of_run(&AskError::from(EngineError::Query {
            message: "é".repeat(100_000),
            code: None,
            position: None,
        }));
        assert_eq!(problem.message.chars().count(), MESSAGE_CHARACTERS);
    }
}
