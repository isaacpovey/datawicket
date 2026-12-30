use std::path::PathBuf;

use datawicket_aws::{AwsError, ProfileFault};
use datawicket_core::engine::{EngineDescriptor, EngineError, SpecError};
use datawicket_runtime::ConnectionError;
use datawicket_store::StoreError;
use datawicket_tunnel::{HostKey, TunnelError};
use datawicket_ui::Severity;
use gpui::SharedString;

use super::address::Unreadable;
use crate::{console::sentence, error::AppError};

/// What went wrong with a connection, and what to do about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Trouble {
    pub title: SharedString,
    pub message: SharedString,
    pub severity: Severity,
    pub remedy: Option<Remedy>,
}

/// Something the form can do about it. The test goes on by itself afterwards.
#[derive(Debug, Clone, PartialEq)]
pub enum Remedy {
    SignInToAws {
        profile: String,
    },
    TrustHost(HostKey),
    UnlockKey(PathBuf),
    /// Only the person can run this command.
    CopyCommand(&'static str),
}

impl Trouble {
    fn failed(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            severity: Severity::Failed,
            remedy: None,
        }
    }

    fn needs(remedy: Remedy, (title, message): (&'static str, String)) -> Self {
        Self {
            severity: Severity::NeedsAttention,
            remedy: Some(remedy),
            ..Self::failed(title, message)
        }
    }

    pub fn in_use_as_reader(writers: &[String]) -> Self {
        Self::failed(
            "This change would break a reader connection",
            format!(
                "First select “Use writer” under Reader for {}.",
                writers.join(", ")
            ),
        )
    }

    pub fn not_saved(error: &AppError) -> Self {
        if let AppError::ConnectionsNotChanged(StoreError::ReaderConflict { writers }) = error {
            return Self::in_use_as_reader(writers);
        }
        let reason = sentence(&error.to_string());
        Self::failed("The connection was not saved", reason)
    }

    pub fn stopped(reason: &str) -> Self {
        Self::failed("The test stopped", sentence(reason))
    }

    pub fn of_test(error: &ConnectionError) -> Self {
        match error {
            ConnectionError::Aws(error) => Self::of_aws(error),
            ConnectionError::Tunnel(error) => Self::of_tunnel(error),
            ConnectionError::Engine(error) => of_engine(error),
            ConnectionError::NoPassword(_) => Self::failed(
                "No password is saved",
                "Fill in the password, then test again.",
            ),
            ConnectionError::Secrets(error) => {
                Self::failed("The Keychain cannot be used", sentence(&error.to_string()))
            }
            ConnectionError::Settings(_)
            | ConnectionError::Store(_)
            | ConnectionError::UnknownEngine(_)
            | ConnectionError::ClosedWhileOpening => Self::stopped(&error.to_string()),
        }
    }

    pub fn of_aws(error: &AwsError) -> Self {
        match error {
            AwsError::SessionExpired { profile } => expired(profile),
            AwsError::MissingTool(tool) => missing_tool(tool, "test again"),
            AwsError::Broken { profile, fault } => Self::failed(
                format!("The AWS profile {profile} cannot be used"),
                format!("{} {}", sentence(&fault.to_string()), next_for(*fault)),
            ),
            AwsError::SignInFailed { .. } | AwsError::SignInTimedOut(_) => Self::failed(
                "You are not signed in to AWS",
                format!("{} Test again to start over.", sentence(&error.to_string())),
            ),
            AwsError::MissingRegion | AwsError::Signing => {
                Self::failed("AWS gave no sign-in token", sentence(&error.to_string()))
            }
        }
    }

    pub fn of_tunnel(error: &TunnelError) -> Self {
        let reason = sentence(&error.to_string());
        let advice = match error {
            TunnelError::AwsSessionExpired { profile } => return expired(profile),
            // The app looks for the programs behind a tunnel when it starts.
            TunnelError::MissingTool(tool) => {
                return missing_tool(tool, "quit DataWicket and open it again");
            }
            TunnelError::UnknownHost(key) => return unknown_host(key),
            TunnelError::KeyNeedsPassphrase { key } => {
                return locked_key(key.clone(), "Type its passphrase to go on.");
            }
            TunnelError::WrongPassphrase { key } => {
                return locked_key(key.clone(), "That was not its passphrase. Try again.");
            }
            TunnelError::HostKeyChanged { host } => {
                return Self::failed(
                    format!("{host} is not the server it was"),
                    "Its SSH key is not the one on record, so somebody may be in between. \
                     Nothing was sent. Ask whoever runs the server whether its key was replaced.",
                );
            }
            TunnelError::HostKeyRevoked { host } => {
                return Self::failed(
                    format!("The SSH key of {host} was revoked"),
                    "Nothing was sent. Ask whoever runs the server for its new key.",
                );
            }
            TunnelError::SignInRefused { .. } => "Check the SSH user and key.",
            TunnelError::Unreachable { .. } => {
                "Check the SSH host, and whether you need a VPN to reach it."
            }
            TunnelError::UnreadableKey { .. } => "Check the path of the key.",
            TunnelError::SessionEnded | TunnelError::TimedOut(_) => {
                "Check that the bastion runs, and that you may start a session on it."
            }
            TunnelError::Config(_) | TunnelError::KnownHosts { .. } => {
                "Correct the file, then test again."
            }
            TunnelError::Agent(_)
            | TunnelError::Ssh(_)
            | TunnelError::PortTaken
            | TunnelError::PortCheck(_)
            | TunnelError::Command(_)
            | TunnelError::LocalSocket(_)
            | TunnelError::ShuttingDown(_) => "Test again.",
        };
        Self::failed("The tunnel did not open", format!("{reason} {advice}"))
    }
}

fn expired(profile: &str) -> Trouble {
    let remedy = Remedy::SignInToAws {
        profile: profile.to_owned(),
    };
    let message = format!("Sign in to {profile} in your browser. The test continues by itself.");
    Trouble::needs(remedy, ("Your AWS session has expired", message))
}

fn unknown_host(key: &HostKey) -> Trouble {
    let message = format!(
        "{} shows the key {}. Trust it only if whoever runs the server gave you the same one.",
        key.host().host,
        key.fingerprint()
    );
    let title = "This SSH server is new to you";
    Trouble::needs(Remedy::TrustHost(key.clone()), (title, message))
}

fn locked_key(key: PathBuf, advice: &str) -> Trouble {
    let message = format!("{} is locked. {advice}", key.display());
    Trouble::needs(
        Remedy::UnlockKey(key),
        ("Your SSH key needs its passphrase", message),
    )
}

fn missing_tool(tool: &str, next: &str) -> Trouble {
    let command = match tool {
        "aws" => Some("brew install awscli"),
        "session-manager-plugin" => Some("brew install --cask session-manager-plugin"),
        _ => None,
    };
    let title = format!("{tool} is not installed");
    match command {
        Some(command) => Trouble {
            severity: Severity::NeedsAttention,
            remedy: Some(Remedy::CopyCommand(command)),
            ..Trouble::failed(title, format!("Run “{command}”, then {next}."))
        },
        None => Trouble::failed(title, format!("Install it, then {next}.")),
    }
}

fn next_for(fault: ProfileFault) -> &'static str {
    match fault {
        ProfileFault::Files => "Correct ~/.aws/config or ~/.aws/credentials.",
        ProfileFault::Missing => "Choose another profile.",
        ProfileFault::Settings => "Correct it in ~/.aws/config, or choose another profile.",
        ProfileFault::Process => "Run that command in a terminal to see why.",
        ProfileFault::NoKeys | ProfileFault::TimedOut => "Check your network, then test again.",
    }
}

fn of_engine(error: &EngineError) -> Trouble {
    let reason = sentence(&error.to_string());
    let (title, advice) = match error {
        EngineError::AwsSessionExpired { profile } => return expired(profile),
        EngineError::MissingTool(tool) => return missing_tool(tool, "test again"),
        EngineError::Unreachable { host } => {
            return Trouble::failed(
                format!("No answer from {host}"),
                "Check the host and port, and whether you need a tunnel or a VPN to reach it.",
            );
        }
        EngineError::SignInRefused => (
            "The server refused the sign-in",
            "Check the user name, and the password or AWS profile.",
        ),
        EngineError::Certificate { .. } => (
            "The certificate is not trusted",
            "Check the host. If its certificate comes from your own authority, fill in the root \
             certificate.",
        ),
        EngineError::TimedOut(_) => (
            "The server took too long",
            "Check the host and port, then test again.",
        ),
        EngineError::Query { .. }
        | EngineError::Refused(_)
        | EngineError::Cancelled
        | EngineError::EditConflict { .. }
        | EngineError::PartlySaved { .. }
        | EngineError::Reconnected
        | EngineError::Unsupported(_)
        | EngineError::Lost
        | EngineError::StopUnconfirmed(_)
        | EngineError::Driver(_) => return Trouble::failed("Could not connect", reason),
    };
    Trouble::failed(title, advice)
}

/// Why a URL does not fill in the fields, in words for whoever pasted it.
pub fn url_advice(reason: &Unreadable, engines: &[&EngineDescriptor]) -> String {
    let error = match reason {
        Unreadable::Scheme => {
            let starts: Vec<_> = engines
                .iter()
                .flat_map(|engine| engine.url_schemes)
                .map(|scheme| format!("{scheme}://"))
                .collect();
            return format!("A URL starts with {}.", alternatives(&starts));
        }
        Unreadable::Refused(error) => error,
    };
    match error {
        SpecError::UnknownUrl => {
            "This URL cannot be read. It should look like scheme://user@host:port/database."
        }
        SpecError::MissingUser => {
            "The URL has a password but no user name. Write it as user@ before the host."
        }
        SpecError::ConflictingOption(name) => {
            return format!(
                "The option {name} disagrees with the rest of the URL. Take one of the two out."
            );
        }
        SpecError::EmbeddedCredentials => {
            "The URL has a secret key in it, which is not kept. Choose how to sign in below."
        }
        SpecError::MissingRegion => "The URL does not say which AWS region it is for.",
        SpecError::NeedsVerifiedTls => {
            "Signing in this way needs TLS with a checked certificate. Change the TLS options."
        }
        SpecError::SignIn(_) | SpecError::Route(_) => {
            "The URL asks for a way to connect that DataWicket does not have."
        }
    }
    .to_owned()
}

/// `a, b or c`.
pub fn alternatives(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} or {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn tunnel(error: TunnelError) -> ConnectionError {
        ConnectionError::Tunnel(Arc::new(error))
    }

    #[test]
    fn trouble_the_form_can_help_with_has_a_remedy() {
        let profile = || "shop".to_owned();
        let sign_in = || Some(Remedy::SignInToAws { profile: profile() });
        let key = || PathBuf::from("/keys/id_ed25519");
        let host = || "bastion.example.com".to_owned();
        let cases = [
            (
                AwsError::SessionExpired { profile: profile() }.into(),
                sign_in(),
            ),
            (
                EngineError::AwsSessionExpired { profile: profile() }.into(),
                sign_in(),
            ),
            (
                tunnel(TunnelError::AwsSessionExpired { profile: profile() }),
                sign_in(),
            ),
            (
                tunnel(TunnelError::KeyNeedsPassphrase { key: key() }),
                Some(Remedy::UnlockKey(key())),
            ),
            (
                tunnel(TunnelError::WrongPassphrase { key: key() }),
                Some(Remedy::UnlockKey(key())),
            ),
            (
                AwsError::MissingTool("aws").into(),
                Some(Remedy::CopyCommand("brew install awscli")),
            ),
            (
                tunnel(TunnelError::MissingTool("session-manager-plugin")),
                Some(Remedy::CopyCommand(
                    "brew install --cask session-manager-plugin",
                )),
            ),
            // There is no way past these two.
            (tunnel(TunnelError::HostKeyChanged { host: host() }), None),
            (tunnel(TunnelError::HostKeyRevoked { host: host() }), None),
            (EngineError::SignInRefused.into(), None),
        ];
        for (error, remedy) in cases {
            assert_eq!(Trouble::of_test(&error).remedy, remedy, "{error}");
        }
    }

    #[test]
    pub fn alternatives_read_as_a_sentence() {
        let words = ["a", "b", "c"].map(str::to_owned);
        for (count, text) in ["", "a", "a or b", "a, b or c"].into_iter().enumerate() {
            assert_eq!(alternatives(&words[..count]), text);
        }
    }
}
