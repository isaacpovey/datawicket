use datawicket_core::connection::Environment;
use gpui::{
    App, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::tooltip::Tooltip;

use crate::{
    icon::{Icon, Logo},
    tokens::{ActiveTokens, Tokens},
};

/// Which database this is, as a word. Production is red so it is never missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, IntoElement)]
pub struct EnvironmentTag(pub Environment);

impl EnvironmentTag {
    fn word(self) -> &'static str {
        match self.0 {
            Environment::Production => "prod",
            Environment::Staging => "staging",
            Environment::Development => "dev",
        }
    }

    fn color(self, tokens: &Tokens) -> Hsla {
        match self.0 {
            Environment::Production => tokens.red,
            Environment::Staging => tokens.amber,
            Environment::Development => tokens.dim,
        }
    }
}

impl RenderOnce for EnvironmentTag {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex_none()
            .text_size(px(11.5))
            .text_color(self.color(cx.tokens()))
            .child(self.word())
    }
}

/// Logo, name, environment: the one way a connection is shown anywhere.
/// A name that does not fit is cut short, with the full name on hover.
/// In a space wider than it needs, the environment sits at the far edge.
#[derive(Debug, Clone, PartialEq, IntoElement)]
pub struct ConnectionLabel {
    logo: Logo,
    name: SharedString,
    environment: Environment,
    gap: Pixels,
}

impl ConnectionLabel {
    pub fn new(logo: Logo, name: impl Into<SharedString>, environment: Environment) -> Self {
        Self {
            logo,
            name: name.into(),
            environment,
            gap: px(8.),
        }
    }

    /// Closer together than in a list, to fit in a chip.
    pub fn gap(self, gap: Pixels) -> Self {
        Self { gap, ..self }
    }
}

impl RenderOnce for ConnectionLabel {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let full_name = self.name.clone();
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.gap)
            .child(Icon::from(self.logo))
            .child(
                div()
                    .id("name")
                    .flex_grow(1.)
                    .min_w_0()
                    .truncate()
                    .child(self.name)
                    .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx)),
            )
            .child(EnvironmentTag(self.environment))
    }
}
