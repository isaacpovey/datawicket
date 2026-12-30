use datawicket_core::agent::AgentIdentity;
use datawicket_link::friendly_name;
use datawicket_ui::{Icon, IconName, Logo, Tokens};
use gpui::{Div, ParentElement, Styled, div, px};

/// A logo only when macOS checked who signed the program, because any program can use any name.
pub fn agent_icon(identity: &AgentIdentity) -> Icon {
    let name = friendly_name(identity);
    let logos = [Logo::ClaudeCode, Logo::Codex, Logo::T3Code];
    let mut logos = logos.into_iter();
    match logos.find(|logo| Some(logo.word()) == name) {
        Some(logo) => logo.into(),
        None => IconName::Terminal.into(),
    }
}

pub fn agent_tile(identity: &AgentIdentity, tokens: &Tokens) -> Div {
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
        .child(agent_icon(identity).size(px(18.)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_checked_program_gets_a_logo() {
        let signed = |team: &str, identifier: &str| AgentIdentity::Verified {
            team: team.to_owned(),
            identifier: identifier.to_owned(),
        };
        let unsigned = AgentIdentity::Unverified {
            path: "/tmp/Claude Code".into(),
            code_hash: vec![1],
            script: None,
        };
        let claude = "com.anthropic.claude-code";
        for (identity, icon) in [
            (signed("Q6L2SF6YDW", claude), Logo::ClaudeCode.into()),
            (signed("2DC432GLL2", "codex"), Logo::Codex.into()),
            (
                signed("ARK85ZXQ4Z", "com.t3tools.t3code"),
                Logo::T3Code.into(),
            ),
            (signed("AAAAAAAAAA", claude), IconName::Terminal.into()),
            (unsigned, IconName::Terminal.into()),
        ] {
            let icon: Icon = icon;
            assert_eq!(agent_icon(&identity), icon, "{identity:?}");
        }
    }
}
