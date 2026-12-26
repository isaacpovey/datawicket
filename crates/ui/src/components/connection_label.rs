use datawicket_core::connection::Environment;
use gpui::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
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
    pub fn word(self) -> &'static str {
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
    id: ElementId,
    connection: ConnectionFace,
    gap: Pixels,
    trouble: Option<SharedString>,
}

/// What tells one connection from another at a glance.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionFace {
    pub logo: Logo,
    pub name: SharedString,
    pub environment: Environment,
}

impl ConnectionFace {
    /// What a screen reader gets for it.
    pub fn in_words(&self) -> SharedString {
        let environment = EnvironmentTag(self.environment).word();
        format!("{}, {}, {environment}", self.name, self.logo.word()).into()
    }
}

impl ConnectionLabel {
    /// Labels side by side need different ids, or only one shows its full name on hover.
    pub fn new(id: impl Into<ElementId>, connection: ConnectionFace) -> Self {
        Self {
            id: id.into(),
            connection,
            gap: px(8.),
            trouble: None,
        }
    }

    /// Closer together than in a list, to fit in a chip.
    pub fn gap(self, gap: Pixels) -> Self {
        Self { gap, ..self }
    }

    /// Said behind the full name, on hover.
    pub fn trouble(self, trouble: impl Into<SharedString>) -> Self {
        Self {
            trouble: Some(trouble.into()),
            ..self
        }
    }
}

impl RenderOnce for ConnectionLabel {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let ConnectionFace {
            logo,
            name,
            environment,
        } = self.connection;
        let hint = match self.trouble {
            Some(trouble) => format!("{name}: {trouble}").into(),
            None => name.clone(),
        };
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.gap)
            .child(Icon::from(logo))
            .child(
                div()
                    .id(self.id)
                    .flex_grow(1.)
                    .min_w_0()
                    .truncate()
                    .child(name)
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx)),
            )
            .child(EnvironmentTag(environment))
    }
}
