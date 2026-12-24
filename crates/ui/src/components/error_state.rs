use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Window, div, prelude::FluentBuilder, px,
};

use super::Tone;
use crate::{
    icon::{Icon, IconName},
    tokens::ActiveTokens,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Something you can put right, such as an expired session.
    NeedsAttention,
    Failed,
}

/// Says what went wrong and what to do next.
#[derive(IntoElement)]
pub struct ErrorState {
    icon: IconName,
    title: SharedString,
    message: SharedString,
    severity: Severity,
    action: Option<AnyElement>,
}

impl ErrorState {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            icon: IconName::Close,
            title: title.into(),
            message: message.into(),
            severity: Severity::Failed,
            action: None,
        }
    }

    pub fn icon(self, icon: IconName) -> Self {
        Self { icon, ..self }
    }

    pub fn severity(self, severity: Severity) -> Self {
        Self { severity, ..self }
    }

    pub fn action(self, action: impl IntoElement) -> Self {
        Self {
            action: Some(action.into_any_element()),
            ..self
        }
    }
}

impl RenderOnce for ErrorState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let (color, fill) = match self.severity {
            Severity::NeedsAttention => Tone::Warning,
            Severity::Failed => Tone::Danger,
        }
        .colors(tokens);
        div()
            .p(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(9.))
            .bg(fill)
            .child(div().text_color(color).child(Icon::from(self.icon)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(self.title))
                    .child(div().text_color(tokens.muted).child(self.message)),
            )
            .when_some(self.action, |banner, action| banner.child(action))
    }
}
