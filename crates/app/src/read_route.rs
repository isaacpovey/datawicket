use std::sync::Arc;

use datawicket_core::{
    connection::Target,
    engine::{EngineError, Session},
};
use datawicket_runtime::{ConnectionError, ConnectionSettings, Connections};
use datawicket_ui::{Pill, Tone};
use gpui::{App, ClickEvent, Window};

#[derive(Debug, Clone, thiserror::Error)]
pub enum AskError {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    /// What was allowed or answered in the tab was about another server or environment.
    #[error("the connection was changed")]
    Moved,
    /// Nobody said how it ended.
    #[error("the work stopped without an answer")]
    NoAnswer,
}

impl AskError {
    /// Whether the server may still be at work.
    pub fn leaves_open(&self) -> bool {
        matches!(
            self,
            Self::NoAnswer
                | Self::Connection(ConnectionError::Engine(
                    EngineError::Lost | EngineError::StopUnconfirmed(_)
                ))
        )
    }
}

impl From<EngineError> for AskError {
    fn from(error: EngineError) -> Self {
        Self::Connection(error.into())
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum ReadRoute {
    #[default]
    Automatic,
    Writer,
}

impl ReadRoute {
    pub fn toggled(self) -> Self {
        match self {
            Self::Automatic => Self::Writer,
            Self::Writer => Self::Automatic,
        }
    }

    /// A tab's rows and approvals only apply to the endpoints it was opened for.
    pub async fn open_at(
        self,
        connections: &Connections,
        expected: &ConnectionSettings,
    ) -> Result<Arc<dyn Session>, AskError> {
        let key = crate::sidebar::person(expected.writer.id);
        let (session, opened) = match self {
            Self::Automatic => connections.open_with_settings(key).await?,
            Self::Writer => connections.open_writer_with_settings(key).await?,
        };
        expected
            .is_same_place(&opened)
            .then_some(session)
            .ok_or(AskError::Moved)
    }

    pub fn pill(
        self,
        target: &Target,
        toggle: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    ) -> Option<Pill> {
        let (writer, hint) = match (&target.reader, target.read_preference()) {
            (Some(_), _) => ("Writer reads", "Read from the writer in this tab"),
            (None, Some(mode)) if !mode.eq_ignore_ascii_case("primary") => {
                ("Primary reads", "Read from the primary in this tab")
            }
            _ => return None,
        };
        let (pill, hint) = match self {
            Self::Automatic => (Pill::new("Auto reads"), hint),
            Self::Writer => (
                Pill::new(writer).tone(Tone::Accent),
                "Use automatic routing in this tab",
            ),
        };
        Some(match toggle {
            Some(toggle) => pill.on_click(hint, toggle),
            None => pill,
        })
    }
}
