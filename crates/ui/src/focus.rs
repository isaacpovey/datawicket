use gpui::{BoxShadow, InteractiveElement, Styled, px};

use crate::tokens::Tokens;

/// Makes an element reachable with Tab and shows a ring while the keyboard is in use.
pub trait FocusRing: InteractiveElement + Sized {
    fn focus_ring(self, tokens: &Tokens) -> Self {
        self.tab_index(0)
            .focus_visible(|style| style.border_color(tokens.accent).shadow(vec![ring(tokens)]))
    }
}

pub fn ring(tokens: &Tokens) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), tokens.accent)
        .spread_radius(px(2.))
        .inset()
}

impl<T: InteractiveElement> FocusRing for T {}
