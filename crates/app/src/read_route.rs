use std::sync::Arc;

use datawicket_core::{connection::Target, engine::Session};
use datawicket_runtime::{ConnectionError, Connections, SessionKey};
use datawicket_ui::{Pill, Tone};
use gpui::{App, ClickEvent, Window};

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

    pub async fn open(
        self,
        connections: &Connections,
        key: SessionKey,
    ) -> Result<Arc<dyn Session>, ConnectionError> {
        match self {
            Self::Automatic => connections.open(key).await,
            Self::Writer => connections.open_writer(key).await,
        }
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
