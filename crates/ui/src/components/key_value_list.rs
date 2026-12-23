use gpui::{
    AnyElement, App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px,
};

use crate::tokens::ActiveTokens;

/// Facts about one thing, as in the details panel.
#[derive(IntoElement, Default)]
pub struct KeyValueList {
    rows: Vec<(SharedString, AnyElement)>,
}

impl KeyValueList {
    pub fn row(mut self, key: impl Into<SharedString>, value: impl IntoElement) -> Self {
        self.rows.push((key.into(), value.into_any_element()));
        self
    }
}

impl RenderOnce for KeyValueList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let key_color = cx.tokens().dim;
        let rows = self.rows.into_iter().map(move |(key, value)| {
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(112.))
                        .flex_none()
                        .text_color(key_color)
                        .child(key),
                )
                .child(div().flex_1().min_w_0().flex().child(value))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .pt(px(4.))
            .px(px(16.))
            .pb(px(16.))
            .children(rows)
    }
}
