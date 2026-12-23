use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px,
};
use gpui_component::tooltip::Tooltip;

use super::ClickHandler;
use crate::{
    focus::FocusRing,
    icon::Icon,
    tokens::{ActiveTokens, Tokens},
};

/// What a colour means. Never used for decoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Danger,
    Warning,
    Success,
}

impl Tone {
    /// Text colour and the fill behind it.
    pub(super) fn colors(self, tokens: &Tokens) -> (Hsla, Hsla) {
        match self {
            Self::Neutral => (tokens.muted, tokens.raised),
            Self::Accent => (tokens.accent, tokens.accent_background),
            Self::Danger => (tokens.red, tokens.red_background),
            Self::Warning => (tokens.amber, tokens.amber_background),
            Self::Success => (tokens.green, tokens.green_background),
        }
    }
}

/// A short fact, such as "Read only".
#[derive(IntoElement)]
pub struct Pill {
    label: SharedString,
    icon: Option<Icon>,
    tone: Tone,
    action: Option<PillAction>,
}

struct PillAction {
    /// Shown on hover, because the label only says how things are now.
    hint: SharedString,
    on_click: ClickHandler,
}

impl Pill {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            tone: Tone::Neutral,
            action: None,
        }
    }

    pub fn icon(self, icon: impl Into<Icon>) -> Self {
        Self {
            icon: Some(icon.into().size(px(14.))),
            ..self
        }
    }

    pub fn tone(self, tone: Tone) -> Self {
        Self { tone, ..self }
    }

    /// Lets a click change the fact. The hint says what the click does.
    pub fn on_click(
        self,
        hint: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            action: Some(PillAction {
                hint: hint.into(),
                on_click: Box::new(handler),
            }),
            ..self
        }
    }
}

impl RenderOnce for Pill {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let (color, fill) = self.tone.colors(tokens);
        div()
            .id(ElementId::Name(self.label.clone()))
            .h(px(22.))
            .px(px(8.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .rounded(px(5.))
            .bg(fill)
            .text_color(color)
            .text_size(px(12.))
            .when_some(self.icon, |pill, icon| pill.child(icon))
            .child(self.label.clone())
            .when_some(self.action, |pill, PillAction { hint, on_click }| {
                pill.role(Role::Button)
                    .aria_label(self.label)
                    .hover(|style| style.opacity(0.8))
                    .focus_ring(tokens)
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                    .on_click(on_click)
            })
    }
}
