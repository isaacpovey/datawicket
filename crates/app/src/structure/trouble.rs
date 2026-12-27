use datawicket_core::engine::EngineError;
use datawicket_runtime::ConnectionError;
use datawicket_ui::{Button, ErrorState, IconName, Severity};
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};

use crate::{
    actions::{CancelRun, with_shortcut},
    console::sentence,
    read_route::AskError,
};

/// Why there is nothing newer to show, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub title: SharedString,
    pub message: SharedString,
    pub severity: Severity,
    pub remedy: Option<Remedy>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remedy {
    LoadAgain,
    CopyAgain,
    Reconnect,
    SignInToAws(String),
    CancelSignIn,
}

/// Signing in to AWS, which happens in the browser. Dropping it ends that.
pub struct SigningIn {
    /// Shown in place of the offer to sign in.
    pub trouble: Trouble,
    _work: Task<()>,
}

impl SigningIn {
    pub fn new(profile: &str, work: Task<()>) -> Self {
        let trouble = Trouble {
            title: "Finish signing in to AWS in your browser".into(),
            message: format!("Signing in to the profile {profile}.").into(),
            severity: Severity::NeedsAttention,
            remedy: Some(Remedy::CancelSignIn),
        };
        Self {
            trouble,
            _work: work,
        }
    }
}

impl Remedy {
    pub fn label(&self) -> &'static str {
        match self {
            Self::LoadAgain | Self::CopyAgain => "Try again",
            Self::Reconnect => "Reconnect",
            Self::SignInToAws(_) => "Sign in to AWS",
            Self::CancelSignIn => "Cancel",
        }
    }
}

impl Trouble {
    pub fn connection_changed() -> Self {
        Self {
            title: "The connection was changed".into(),
            message: "What was here came from its settings before that.".into(),
            severity: Severity::NeedsAttention,
            remedy: Some(Remedy::Reconnect),
        }
    }

    pub fn connection_deleted() -> Self {
        Self {
            title: "The connection was deleted".into(),
            message: "Close this tab, or add the connection again.".into(),
            severity: Severity::NeedsAttention,
            remedy: None,
        }
    }

    pub fn has_no_source(name: &str) -> Self {
        Self {
            title: "Nothing was copied".into(),
            message: format!("The server has no SQL that would create {name}.").into(),
            severity: Severity::NeedsAttention,
            remedy: None,
        }
    }

    /// Trying again is about the copy then, and not about the page.
    pub fn about_copying(self) -> Self {
        let remedy = self.remedy.map(|remedy| match remedy {
            Remedy::LoadAgain => Remedy::CopyAgain,
            Remedy::CopyAgain
            | Remedy::Reconnect
            | Remedy::SignInToAws(_)
            | Remedy::CancelSignIn => remedy,
        });
        Self { remedy, ..self }
    }

    pub fn failed(title: &'static str, reason: &str) -> Self {
        Self {
            title: title.into(),
            message: sentence(reason).into(),
            severity: Severity::Failed,
            remedy: Some(Remedy::LoadAgain),
        }
    }

    /// `title` is for when the server itself gave the reason.
    pub fn of(title: &'static str, error: &AskError) -> Self {
        let error = match error {
            AskError::Connection(error) => error,
            AskError::Moved => return Self::connection_changed(),
            AskError::NoAnswer => return Self::failed(title, &error.to_string()),
        };
        if let Some(profile) = error.expired_profile() {
            return Self {
                title: "Your AWS session has expired".into(),
                message: format!("Sign in to the profile {profile} to go on.").into(),
                severity: Severity::NeedsAttention,
                remedy: Some(Remedy::SignInToAws(profile.to_owned())),
            };
        }
        let failed = |title| Self::failed(title, &error.to_string());
        let could_not_connect = Self {
            remedy: Some(Remedy::Reconnect),
            ..failed("Could not connect")
        };
        let ConnectionError::Engine(error) = error else {
            return could_not_connect;
        };
        match error {
            EngineError::Lost | EngineError::StopUnconfirmed(_) => Self {
                remedy: Some(Remedy::Reconnect),
                ..failed("The connection was lost")
            },
            EngineError::Unreachable { .. }
            | EngineError::SignInRefused
            | EngineError::AwsSessionExpired { .. }
            | EngineError::MissingTool(_)
            | EngineError::Certificate { .. } => could_not_connect,
            EngineError::Cancelled
            | EngineError::TimedOut(_)
            | EngineError::EditConflict { .. }
            | EngineError::Refused(_)
            | EngineError::Query { .. }
            | EngineError::PartlySaved { .. }
            | EngineError::Reconnected
            | EngineError::Unsupported(_)
            | EngineError::Driver(_) => failed(title),
        }
    }
}

pub fn trouble_view(
    (id, trouble): (&'static str, &Trouble),
    put_right: impl Fn(&Remedy, &mut Window, &mut App) + 'static,
    window: &Window,
) -> AnyElement {
    let Trouble {
        title,
        message,
        severity,
        remedy,
    } = trouble.clone();
    let state = ErrorState::new(title, message).severity(severity);
    let state = match remedy {
        Some(remedy) => {
            let button = Button::new(remedy.label());
            let (state, button) = match remedy {
                Remedy::CancelSignIn => (
                    state.icon(IconName::Clock),
                    with_shortcut(button, &CancelRun, window),
                ),
                Remedy::LoadAgain
                | Remedy::CopyAgain
                | Remedy::Reconnect
                | Remedy::SignInToAws(_) => (state, button),
            };
            state.action(button.on_click(move |_, window, cx| put_right(&remedy, window, cx)))
        }
        None => state,
    };
    let place = div().id(id).flex_none().max_h(px(200.));
    place
        .overflow_y_scroll()
        .p(px(12.))
        .child(state)
        .into_any_element()
}
