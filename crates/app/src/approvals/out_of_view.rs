//! What a screen reader gets of a request besides what is in view. GPUI tells it about nothing
//! else, and the buttons would come right after what fits in the window.

use std::ops::Range;

use gpui::{
    Context, Div, InteractiveElement, ParentElement, Stateful, Styled, Window, div, px, text,
};

use super::{parts::Part, request::Request};
use crate::console::count;

/// On either side of the view. Each is laid out again for every frame.
const MOST_PARTS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Above,
    Below,
}

impl Side {
    /// The parts next to the view, and how many there are beyond them.
    fn nearest(self, parts: Range<usize>) -> (Range<usize>, usize) {
        let beyond = parts.len().saturating_sub(MOST_PARTS);
        match self {
            Self::Above => (parts.start + beyond..parts.end, beyond),
            Self::Below => (parts.start..parts.end - beyond, beyond),
        }
    }

    fn left_out(self, parts: usize) -> Option<String> {
        let key = match self {
            Self::Above => "Page Up",
            Self::Below => "Page Down",
        };
        let parts = u64::try_from(parts).unwrap_or(u64::MAX);
        (parts > 0).then(|| {
            let parts = count(parts, "part");
            format!("{parts} of this request left out here. {key} scrolls there.")
        })
    }
}

impl Request {
    /// Has no height, so nothing of it is seen or clicked.
    pub(super) fn out_of_view(
        &self,
        side: Side,
        (window, cx): (&Window, &Context<Self>),
    ) -> Option<Stateful<Div>> {
        if !window.is_a11y_active() {
            return None;
        }
        let (parts, beyond) = side.nearest(self.parts_out_of_view(side));
        // The rows of a result have the keyboard, which can only be in one place.
        let parts = parts.filter(|index| self.parts.get(*index) != Some(&Part::Ending));
        let parts = parts.map(|index| self.part(index, cx));
        let left_out = side.left_out(beyond).map(|words| text!(words));
        let (id, first, last) = match side {
            Side::Above => ("above the view", left_out, None),
            Side::Below => ("below the view", None, left_out),
        };
        let content = div()
            .id(id)
            .flex_none()
            .w_full()
            .h_0()
            .overflow_hidden()
            .px(px(24.));
        Some(content.children(first).children(parts).children(last))
    }

    fn parts_out_of_view(&self, side: Side) -> Range<usize> {
        let all = 0..self.parts.len();
        if self.list.viewport_bounds().size.height == px(0.) {
            return 0..0;
        }
        match side {
            Side::Above => {
                let is_above = |index: &usize| self.list.item_is_above_viewport(*index);
                0..all
                    .take_while(|index| is_above(index) == Some(true))
                    .count()
            }
            Side::Below => {
                // It does not know yet where those are that are far below.
                let is_below = |index: &usize| self.list.item_is_below_viewport(*index);
                let below = all.rev().take_while(|index| is_below(index) != Some(false));
                self.parts.len() - below.count()..self.parts.len()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_too_much_to_read_is_told() {
        for (side, parts, nearest, beyond) in [
            (Side::Above, 0..3, 0..3, 0),
            (Side::Below, 5..105, 5..105, 0),
            (Side::Above, 0..107, 7..107, 7),
            (Side::Below, 5..112, 5..105, 7),
        ] {
            assert_eq!(side.nearest(parts), (nearest, beyond));
            assert_eq!(side.left_out(beyond).is_some(), beyond > 0);
        }
    }
}
