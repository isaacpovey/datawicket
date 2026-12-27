use std::sync::Arc;

use datawicket_core::{connection::Target, engine::Session};
use datawicket_runtime::{ConnectionError, ConnectionSettings, Connections};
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

    /// A tab's rows and approvals only apply to the endpoints it was opened for.
    pub async fn open_at(
        self,
        connections: &Connections,
        expected: &ConnectionSettings,
    ) -> Result<Option<Arc<dyn Session>>, ConnectionError> {
        let key = crate::sidebar::person(expected.writer.id);
        let (session, opened) = match self {
            Self::Automatic => connections.open_with_settings(key).await?,
            Self::Writer => connections.open_writer_with_settings(key).await?,
        };
        Ok(expected.is_same_place(&opened).then_some(session))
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
