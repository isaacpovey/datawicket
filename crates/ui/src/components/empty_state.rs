use gpui::{
    App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::Button;
use crate::tokens::ActiveTokens;

/// Fills an area that has nothing in it yet, and says what to do about it.
#[derive(IntoElement)]
pub struct EmptyState {
    title: SharedString,
    message: Option<SharedString>,
    action: Option<Button>,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::title_only(title)
        }
    }

    pub fn title_only(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: None,
            action: None,
        }
    }

    pub fn action(self, action: Button) -> Self {
        Self {
            action: Some(action),
            ..self
        }
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .when_some(self.message, |state, message| {
                state.child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_color(cx.tokens().muted)
                        .child(message),
                )
            })
            .when_some(self.action, |state, action| {
                state.child(div().pt(px(12.)).child(action))
            })
    }
}
