use std::ops::Range;

use datawicket_ui::{ActiveTokens, code_text};
use gpui::{
    Anchor, AnyElement, Context, Div, Entity, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Render,
    Stateful, StatefulInteractiveElement, Styled, StyledText, Window, anchored, deferred, div,
    point, prelude::FluentBuilder, px, uniform_list,
};
use gpui_component::ThemeStyled;

use super::{
    Suggestion,
    card::{Card, Part},
    completion::Completion,
    keys::{
        AcceptSuggestion, CONTEXT, CONTEXT_WITH_LIST, CloseSuggestions, NextSuggestion,
        PreviousSuggestion, ShowSuggestions,
    },
    list::List,
    typing::Reason,
};
use crate::search_list::Step;

const ROW_HEIGHT: Pixels = px(28.);
const MOST_ROWS: usize = 8;
const LIST_PADDING: Pixels = px(5.);
/// From the edge of the list to its text, which stands under what was typed.
const TEXT_INSET: Pixels = px(16.);
const CARD_WIDTH: Pixels = px(290.);

/// Gives an editor its keys, its list and its cards.
pub fn with_completion(
    editor: Div,
    (completion, cx): (&Entity<Completion>, &gpui::App),
) -> Stateful<Div> {
    let update = |act: fn(&mut Completion, &mut Context<Completion>)| {
        let completion = completion.clone();
        move |cx: &mut gpui::App| completion.update(cx, act)
    };
    let next = update(|it, cx| it.step(Step::Next, cx));
    let previous = update(|it, cx| it.step(Step::Previous, cx));
    let ask = update(|it, cx| it.ask(Reason::Asked, cx));
    let close = update(Completion::close);
    let leave = update(Completion::leave);
    let (accepts, points, opens) = (completion.clone(), completion.clone(), completion.clone());
    editor
        .id("completion")
        .key_context(match completion.read(cx).takes_keys() {
            true => CONTEXT_WITH_LIST,
            false => CONTEXT,
        })
        .on_action(move |_: &NextSuggestion, _, cx| next(cx))
        .on_action(move |_: &PreviousSuggestion, _, cx| previous(cx))
        .on_action(move |_: &ShowSuggestions, _, cx| ask(cx))
        .on_action(move |_: &CloseSuggestions, _, cx| close(cx))
        .on_action(move |_: &AcceptSuggestion, window, cx| {
            accepts.update(cx, |it, cx| it.accept_selected((window, cx)));
        })
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            points.update(cx, |it, cx| match event.pressed_button {
                None => it.point_at(event.position, cx),
                Some(_) => it.leave(cx),
            });
        })
        .on_hover(move |is_inside, _, cx| {
            if !is_inside {
                leave(cx);
            }
        })
        .capture_any_mouse_down(move |event: &MouseDownEvent, _, cx| {
            if event.button == MouseButton::Left && event.modifiers.platform {
                opens.update(cx, |it, cx| it.open_table_at(event.position, cx));
            }
        })
        .child(completion.clone())
}

impl Render for Completion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let popup = match (self.list(), self.pointed()) {
            (Some(list), _) => self.list_popup(list, cx),
            (None, Some(named)) => self
                .card(&named.subject, cx)
                .map(|card| (named.range.start, card_view(&card, cx))),
            (None, None) => None,
        };
        div().children(popup.and_then(|popup| self.popup(popup, cx)))
    }
}

impl Completion {
    fn popup(&self, (start, content): (usize, Div), cx: &Context<Self>) -> Option<AnyElement> {
        // `None` when it was scrolled out of sight.
        let word = self.editor.read(cx).range_to_bounds(&(start..start))?;
        let frame = div()
            .occlude()
            .popover_style(cx)
            .rounded(px(9.))
            .border_1()
            .border_color(cx.tokens().strong_line)
            .overflow_hidden()
            .child(content);
        let place = anchored()
            .anchor(Anchor::TopLeft)
            .attach(word, Anchor::BottomLeft)
            .offset(point(-TEXT_INSET, px(4.)))
            .snap_to_window_with_margin(px(8.))
            .child(frame);
        Some(deferred(place).into_any_element())
    }

    fn list_popup(&self, list: &List, cx: &Context<Self>) -> Option<(usize, Div)> {
        let selected = list.found.get(list.selected)?;
        let card = selected.subject.as_ref();
        let card = card.and_then(|subject| self.card(subject, cx));
        let (found, highlighted) = (list.found.clone(), list.selected);
        let rows = uniform_list(
            "suggestions",
            found.len(),
            cx.processor(move |_, visible: Range<usize>, _, cx| {
                visible
                    .filter_map(|position| Some((position, found.get(position)?)))
                    .map(|(position, suggestion)| {
                        row(suggestion, (position, position == highlighted), cx)
                    })
                    .collect::<Vec<_>>()
            }),
        );
        let shown = list.found.len().min(MOST_ROWS);
        let height = std::iter::repeat_n(ROW_HEIGHT, shown).sum::<Pixels>();
        let rows = div()
            .p(LIST_PADDING)
            .child(rows.track_scroll(&list.scroll).h(height));
        let line = cx.tokens().line;
        let note = list.note.clone().map(|note| {
            div()
                .px(px(16.))
                .py(px(8.))
                .border_t_1()
                .border_color(line)
                .text_size(px(11.5))
                .text_color(cx.tokens().dim)
                .truncate()
                .child(note)
        });
        let rows = div()
            .flex_none()
            .w(width(&list.found))
            .child(rows)
            .children(note);
        let popup = div()
            .flex()
            .child(rows)
            .children(card.map(|card| card_view(&card, cx).border_l_1().border_color(line)));
        Some((selected.inserts.replaces.start, popup))
    }
}

/// Fits the best suggestions, so that a long one far down does not stretch the list.
fn width(found: &[Suggestion]) -> Pixels {
    let characters = |it: &Suggestion| it.label.chars().count() + it.detail.chars().count().min(24);
    let best = found.iter().take(MOST_ROWS);
    match best.map(characters).max().unwrap_or(0) {
        0..=34 => px(310.),
        35..=48 => px(400.),
        _ => px(520.),
    }
}

fn row(
    suggestion: &Suggestion,
    (position, is_selected): (usize, bool),
    cx: &Context<Completion>,
) -> impl IntoElement + use<> {
    let tokens = cx.tokens();
    let typed = HighlightStyle::color(tokens.accent);
    let typed = suggestion.matched.iter().map(|it| (it.clone(), typed));
    let label = StyledText::new(suggestion.label.clone()).with_highlights(typed);
    div()
        .id(position)
        .h(ROW_HEIGHT)
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(10.))
        .rounded(px(6.))
        .when(is_selected, |row| row.bg(tokens.selected))
        .when(!is_selected, |row| row.hover(|row| row.bg(tokens.hover)))
        .child(code_text(label).flex_1().min_w_0().truncate())
        .child(
            code_text(suggestion.detail.clone())
                .text_size(px(11.5))
                .text_color(tokens.dim)
                .max_w(px(180.))
                .truncate(),
        )
        // The editor keeps the keyboard.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(move |completion, _, window, cx| {
            completion.accept(position, (window, cx));
        }))
}

fn card_view(card: &Card, cx: &Context<Completion>) -> Div {
    let tokens = cx.tokens();
    div()
        .w(CARD_WIDTH)
        .max_h(px(234.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(14.))
        .py(px(12.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(card.title.clone()),
                )
                .child(
                    code_text(card.kind.clone())
                        .flex_none()
                        .max_w(px(130.))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(tokens.dim),
                ),
        )
        .children(card.parts.iter().map(|part| part_view(part, cx)))
}

fn part_view(part: &Part, cx: &Context<Completion>) -> Div {
    let words = (!part.words.is_empty()).then(|| {
        div()
            .text_size(px(12.5))
            .line_height(px(18.))
            .child(part.words.clone())
    });
    let code = (!part.code.is_empty()).then(|| {
        code_text(part.code.clone())
            .text_size(px(11.5))
            .line_height(px(18.))
    });
    div()
        .flex()
        .flex_col()
        .text_color(cx.tokens().muted)
        .children(words)
        .children(code)
}
