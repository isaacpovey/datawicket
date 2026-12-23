use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::tooltip::Tooltip;

use super::ClickHandler;
use crate::{
    focus::FocusRing,
    icon::{Icon, IconName},
    tokens::{ActiveTokens, Tokens},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one thing to do next. At most one in a view.
    Primary,
    Plain,
    Quiet,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Label,
    LabelWithIcon(IconName),
    IconOnly(IconName),
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    face: Face,
    kind: ButtonKind,
    shortcut: Option<SharedString>,
    availability: Availability,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(label: impl Into<SharedString>) -> Self {
        let label = label.into();
        Self {
            id: ElementId::Name(label.clone()),
            label,
            face: Face::Label,
            kind: ButtonKind::Plain,
            shortcut: None,
            availability: Availability::Available,
            on_click: None,
        }
    }

    /// A square button. The label is shown on hover and read out by VoiceOver.
    pub fn icon_only(icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            face: Face::IconOnly(icon),
            kind: ButtonKind::Quiet,
            ..Self::new(label)
        }
    }

    /// Needed when two buttons side by side have the same label.
    pub fn id(self, id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            ..self
        }
    }

    pub fn icon(self, icon: IconName) -> Self {
        Self {
            face: Face::LabelWithIcon(icon),
            ..self
        }
    }

    pub fn kind(self, kind: ButtonKind) -> Self {
        Self { kind, ..self }
    }

    pub fn shortcut(self, shortcut: impl Into<SharedString>) -> Self {
        Self {
            shortcut: Some(shortcut.into()),
            ..self
        }
    }

    pub fn availability(self, availability: Availability) -> Self {
        Self {
            availability,
            ..self
        }
    }

    pub fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Box::new(handler)),
            ..self
        }
    }
}

fn paint(kind: ButtonKind, tokens: &Tokens) -> Div {
    let base = div().border_1();
    match kind {
        ButtonKind::Primary => base
            .bg(tokens.text)
            .border_color(transparent_black())
            .text_color(tokens.background)
            .font_weight(FontWeight::MEDIUM),
        ButtonKind::Plain => base
            .border_color(tokens.strong_line)
            .font_weight(FontWeight::MEDIUM),
        ButtonKind::Quiet => base
            .border_color(transparent_black())
            .text_color(tokens.muted),
        ButtonKind::Danger => base
            .border_color(tokens.strong_line)
            .text_color(tokens.red)
            .font_weight(FontWeight::MEDIUM),
    }
}

fn shortcut_hint(shortcut: SharedString, kind: ButtonKind, tokens: &Tokens) -> Div {
    let hint = div()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .child(shortcut);
    match kind {
        ButtonKind::Primary => hint.opacity(0.65),
        ButtonKind::Plain | ButtonKind::Quiet | ButtonKind::Danger => hint.text_color(tokens.dim),
    }
}

fn hover_text(label: &SharedString, shortcut: Option<&SharedString>) -> SharedString {
    match shortcut {
        Some(shortcut) => format!("{label}  {shortcut}").into(),
        None => label.clone(),
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let kind = self.kind;
        let button = paint(kind, tokens)
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .h(px(28.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .rounded(px(6.));
        let button = match self.face {
            Face::Label => button.px(px(10.)).child(self.label),
            Face::LabelWithIcon(icon) => {
                button.px(px(10.)).child(Icon::from(icon)).child(self.label)
            }
            Face::IconOnly(icon) => {
                let hint = hover_text(&self.label, self.shortcut.as_ref());
                button
                    .w(px(28.))
                    .child(Icon::from(icon))
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            }
        };
        let button = match (self.face, self.shortcut) {
            (Face::Label | Face::LabelWithIcon(_), Some(shortcut)) => {
                button.child(shortcut_hint(shortcut, kind, tokens))
            }
            (Face::IconOnly(_), _) | (_, None) => button,
        };
        match self.availability {
            Availability::Unavailable => button.opacity(0.5),
            Availability::Available => button
                .focus_ring(tokens)
                .hover(|style| match kind {
                    ButtonKind::Primary => style.opacity(0.9),
                    ButtonKind::Plain | ButtonKind::Quiet | ButtonKind::Danger => {
                        style.bg(tokens.hover)
                    }
                })
                .when_some(self.on_click, |button, handler| button.on_click(handler)),
        }
    }
}
