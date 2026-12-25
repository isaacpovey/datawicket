//! What a screen reader gets of a request besides what is in view. GPUI tells it about nothing
//! else, and the buttons would come right after what fits in the window.

use std::ops::Range;

use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ListState, ParentElement, Stateful,
    Styled, Window, canvas, div, px, text,
};

use super::{
    parts::Part,
    request::{Request, Stage},
};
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

/// The parts that the list draws. One that was never measured is not among them.
fn in_view((list, parts): (&ListState, usize)) -> Range<usize> {
    let first = list.logical_scroll_top().item_ix.min(parts);
    let is_in_view = |index: &usize| list.item_is_below_viewport(*index) == Some(false);
    let drawn = (first..parts).take_while(is_in_view).count();
    first..first + drawn
}

impl Request {
    pub(super) fn parts_in_view(&self) -> Range<usize> {
        in_view((&self.list, self.parts.len()))
    }

    /// Has no height, so nothing of it is seen or clicked.
    pub(super) fn out_of_view(
        &self,
        (side, in_view): (Side, &Range<usize>),
        (window, cx): (&Window, &Context<Self>),
    ) -> Option<Stateful<Div>> {
        if !window.is_a11y_active() {
            return None;
        }
        let (parts, beyond) = side.nearest(match side {
            Side::Above => 0..in_view.start,
            Side::Below => in_view.end..self.parts.len(),
        });
        let parts = parts.map(|index| self.unseen_part(index, cx));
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

    fn unseen_part(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        match (self.parts.get(index), &self.stage) {
            // The rows of a result have the keyboard, which can only be in one place.
            (Some(Part::Ending), Stage::Ended(ending)) => {
                ending.headline(cx.tokens()).into_any_element()
            }
            _ => self.part(index, cx),
        }
    }

    /// Comes after the list. What is in view is only known once the list is laid out, and until
    /// then it counts as it was before.
    pub(super) fn look_at_view(
        &self,
        assumed: Range<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (list, parts, request) = (self.list.clone(), self.parts.len(), cx.weak_entity());
        canvas(
            move |_, window, cx| {
                if !window.is_a11y_active() || in_view((&list, parts)) == assumed {
                    return;
                }
                // What changes while a window is drawn would not be drawn again. An error means
                // that the request is gone.
                cx.defer(move |cx| request.update(cx, |_, cx| cx.notify()).unwrap_or(()));
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0()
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
