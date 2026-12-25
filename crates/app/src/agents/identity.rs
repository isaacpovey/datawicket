use datawicket_core::agent::AgentIdentity;
use datawicket_ui::{Icon, IconName, Tokens};
use gpui::{Div, ParentElement, Styled, div, px};

pub fn agent_tile(tokens: &Tokens) -> Div {
    div()
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(9.))
        .border_1()
        .border_color(tokens.strong_line)
        .bg(tokens.raised)
        .child(Icon::from(IconName::Terminal).size(px(18.)))
}

/// Green only for what macOS checked.
pub fn identity_line((identity, words): (&AgentIdentity, String), tokens: &Tokens) -> Div {
    let color = match identity {
        AgentIdentity::Verified { .. } => tokens.green,
        AgentIdentity::Unverified { .. } => tokens.amber,
    };
    div()
        .min_w_0()
        .flex()
        .gap(px(6.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color)
        .child(
            div()
                .flex_none()
                .pt(px(3.))
                .child(Icon::from(IconName::Shield).size(px(12.))),
        )
        .child(div().min_w_0().child(words))
}
