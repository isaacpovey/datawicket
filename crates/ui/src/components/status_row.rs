use gpui::{
    App, Hsla, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use crate::{
    icon::{Icon, IconName},
    tokens::{ActiveTokens, Tokens},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    Waiting,
    Failed,
}

impl Progress {
    fn icon(self) -> IconName {
        match self {
            Self::Done => IconName::Check,
            Self::Waiting => IconName::Clock,
            Self::Failed => IconName::Close,
        }
    }

    fn icon_color(self, tokens: &Tokens) -> Hsla {
        match self {
            Self::Done => tokens.green,
            Self::Waiting => tokens.dim,
            Self::Failed => tokens.red,
        }
    }
}

/// One step of something with several, such as testing a connection.
#[derive(IntoElement)]
pub struct StatusRow {
    label: SharedString,
    progress: Progress,
    detail: Option<SharedString>,
}

impl StatusRow {
    pub fn new(label: impl Into<SharedString>, progress: Progress) -> Self {
        Self {
            label: label.into(),
            progress,
            detail: None,
        }
    }

    pub fn detail(self, detail: impl Into<SharedString>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..self
        }
    }
}

impl RenderOnce for StatusRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        div()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .text_color(self.progress.icon_color(tokens))
                    .child(Icon::from(self.progress.icon())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(self.progress == Progress::Waiting, |label| {
                        label.text_color(tokens.muted)
                    })
                    .child(self.label),
            )
            .when_some(self.detail, |row, detail| {
                row.child(div().flex_none().text_color(tokens.dim).child(detail))
            })
    }
}
