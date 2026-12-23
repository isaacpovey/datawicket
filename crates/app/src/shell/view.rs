use datawicket_core::connection::Environment;
use datawicket_ui::{EmptyState, Icon, IconName};
use gpui::{AnyElement, App, IntoElement, SharedString, Window};

use super::layout::TabKind;

/// What fills a tab. The shell draws the frame around it.
pub trait View {
    fn title(&self, cx: &App) -> SharedString;
    fn logo(&self, cx: &App) -> Icon;
    fn environment(&self, cx: &App) -> Option<Environment>;
    /// False while closing would lose something. The view then says what.
    fn can_close(&self, cx: &App) -> bool;
    fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement;
    /// Goes in the strip under the content. No strip when there is nothing to say.
    fn footer(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
    /// Goes in the details panel, when something is selected.
    fn details(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
}

pub fn open_view(kind: TabKind) -> Box<dyn View> {
    match kind {
        TabKind::Query => Box::new(QueryPlaceholder),
    }
}

/// Stands in for the SQL console until #16.
struct QueryPlaceholder;

impl View for QueryPlaceholder {
    fn title(&self, _: &App) -> SharedString {
        "New query".into()
    }

    fn logo(&self, _: &App) -> Icon {
        IconName::Terminal.into()
    }

    fn environment(&self, _: &App) -> Option<Environment> {
        None
    }

    fn can_close(&self, _: &App) -> bool {
        true
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        EmptyState::new(
            "Queries are not here yet",
            "This tab will hold the SQL console.",
        )
        .into_any_element()
    }

    fn footer(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        Some("Not connected".into_any_element())
    }

    fn details(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }
}
