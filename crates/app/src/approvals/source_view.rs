use std::ops::Range;

use datawicket_core::engine::Language;
use datawicket_ui::{ActiveTokens, code_text, read_as};
use gpui::{
    AnyElement, App, AppContext, Context, Div, HighlightStyle, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Task, WeakEntity, Window, accesskit::Role,
    canvas, combine_highlights, div, list, px, text,
};
use gpui_component::{ActiveTheme, highlighter::SyntaxHighlighter};

use super::{
    colors::colors,
    source::{BOX_LABEL, Drawn, Piece, box_label, pieces},
};
use crate::search_list::Step;

/// More than this scroll in a box of their own.
const MOST_IN_FULL: usize = 60;
const BOX_HEIGHT: Pixels = px(330.);
const LINE_HEIGHT: Pixels = px(20.);
const PADDING: Pixels = px(12.);
const BORDERS: Pixels = px(2.);

/// All of one source, and whether its end was on the screen.
pub struct SourceView {
    shown: Option<Highlighted>,
    list: ListState,
    height: Pixels,
    end: End,
    _reading: Task<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    NotSeen,
    Seen,
}

/// Whether the text is there already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    NotYet,
    Shown,
}

struct Highlighted {
    source: String,
    pieces: Vec<Piece>,
    label: SharedString,
    /// The text is never taken from it.
    colors: Option<SyntaxHighlighter>,
}

impl Highlighted {
    fn new((source, language): (String, Option<Language>)) -> Self {
        let pieces = pieces((&source, language));
        Self {
            label: box_label((&pieces, MOST_IN_FULL)).into(),
            pieces,
            colors: colors((&source, language)),
            source,
        }
    }
}

impl SourceView {
    pub fn new((source, language): (String, Option<Language>), cx: &mut Context<Self>) -> Self {
        let reading = cx.background_spawn(async move { Highlighted::new((source, language)) });
        Self {
            shown: None,
            list: ListState::new(0, ListAlignment::Top, BOX_HEIGHT),
            height: BOX_HEIGHT,
            end: End::NotSeen,
            _reading: cx.spawn(async move |view, cx| {
                let shown = reading.await;
                // An error means that the view is gone.
                view.update(cx, |view, cx| view.show(shown, cx))
                    .unwrap_or(());
            }),
        }
    }

    fn show(&mut self, shown: Highlighted, cx: &mut Context<Self>) {
        self.list.reset(shown.pieces.len());
        self.shown = Some(shown);
        cx.notify();
    }

    pub fn reading(&self) -> Reading {
        match self.shown {
            None => Reading::NotYet,
            Some(_) => Reading::Shown,
        }
    }

    pub fn end(&self) -> End {
        self.end
    }

    /// All of the box has to be in view, or scrolling it would pass over lines unseen.
    pub fn fit(&mut self, room: Pixels) {
        // Nothing was drawn yet.
        if room == px(0.) {
            return;
        }
        self.height = (room - PADDING * 2. - BORDERS).clamp(LINE_HEIGHT * 2., BOX_HEIGHT);
    }

    /// Whether there was anything left to scroll in that direction.
    pub fn scroll(&mut self, step: Step, cx: &mut Context<Self>) -> Scrolled {
        let is_long = self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.pieces.len() > MOST_IN_FULL);
        let above = -self.list.scroll_px_offset_for_scrollbar().y;
        let left = match step {
            Step::Previous => above,
            Step::Next => self.list.max_offset_for_scrollbar().y - above,
        };
        if !is_long || left < px(1.) {
            return Scrolled::Not;
        }
        let page = (self.height - LINE_HEIGHT * 2.).max(LINE_HEIGHT);
        self.list.scroll_by(match step {
            Step::Previous => -page,
            Step::Next => page,
        });
        cx.notify();
        Scrolled::Some
    }

    fn piece(&self, (index, view): (usize, WeakEntity<Self>), cx: &App) -> AnyElement {
        let shown = self.shown.as_ref();
        let Some((shown, piece)) = shown.and_then(|it| Some((it, it.pieces.get(index)?))) else {
            return div().into_any_element();
        };
        let tokens = cx.tokens();
        let pieces = shown.pieces.len();
        let number = piece.line.map(|line| line.to_string());
        let drawn = Drawn::of((&shown.source, piece));
        let codes = drawn.codes.iter().map(|code| {
            let style = HighlightStyle {
                color: Some(tokens.amber),
                background_color: Some(tokens.amber_background),
                ..HighlightStyle::default()
            };
            (code.clone(), style)
        });
        let colors = combine_highlights(colors_in((piece, &drawn, shown), cx), codes);
        let colors: Vec<_> = colors.collect();
        let row = div()
            .relative()
            .w_full()
            // Marks on a letter could reach the lines around it.
            .overflow_hidden()
            .min_h(LINE_HEIGHT)
            .line_height(LINE_HEIGHT)
            .flex()
            .gap(px(12.))
            .child(
                div()
                    .w(gutter(pieces))
                    .flex_none()
                    .text_right()
                    .text_color(tokens.dim)
                    .children(number),
            )
            .child(read_as(
                (("piece", index), drawn.in_words(piece)),
                div()
                    .flex_1()
                    .min_w_0()
                    .child(StyledText::new(drawn.text).with_highlights(colors)),
            ));
        match index + 1 == pieces && self.end == End::NotSeen {
            true => row.child(end_marker(view)).into_any_element(),
            false => row.into_any_element(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scrolled {
    Some,
    Not,
}

/// Only the colour, or something else could make text hard to see.
fn colors_in(
    (piece, drawn, shown): (&Piece, &Drawn, &Highlighted),
    cx: &App,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(colors) = &shown.colors else {
        return Vec::new();
    };
    let theme = &cx.theme().highlight_theme;
    let styles = colors.styles(&piece.range, &**theme).into_iter();
    let colors = styles.filter_map(|(range, style)| {
        let start = range.start.max(piece.range.start) - piece.range.start;
        let end = range
            .end
            .min(piece.range.end)
            .checked_sub(piece.range.start)?;
        let place = drawn.place_of(&(start..end.max(start)));
        let style = HighlightStyle {
            color: style.color,
            ..HighlightStyle::default()
        };
        (!place.is_empty()).then_some((place, style))
    });
    colors.collect()
}

fn gutter(lines: usize) -> Pixels {
    let digits = lines.checked_ilog10().unwrap_or(0) + 1;
    (0..digits).fold(px(8.), |width, _| width + px(8.))
}

/// Lies over the last line, and tells when all of that line can be seen.
fn end_marker(view: WeakEntity<SourceView>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let visible = window.content_mask().bounds;
            let is_visible = bounds.top() >= visible.top() - px(1.)
                && bounds.bottom() <= visible.bottom() + px(1.)
                && bounds.bottom() <= window.viewport_size().height;
            if is_visible {
                // What changes while a window is drawn would not be drawn again.
                cx.defer(move |cx| view.update(cx, SourceView::saw_end).unwrap_or(()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .left_0()
    .bottom_0()
    .w_full()
    .h(LINE_HEIGHT)
}

impl SourceView {
    fn saw_end(&mut self, cx: &mut Context<Self>) {
        self.end = End::Seen;
        cx.notify();
    }
}

impl Render for SourceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let label = self.shown.as_ref().map(|shown| shown.label.clone());
        let label = label.unwrap_or_else(|| BOX_LABEL.into());
        let frame = |content: Div| {
            code_text(content)
                .id("source")
                .role(Role::Group)
                .aria_label(label)
                .w_full()
                .px(px(14.))
                .py(PADDING)
                .rounded(px(9.))
                .border_1()
                .border_color(tokens.line)
                .bg(tokens.raised)
        };
        let view = cx.weak_entity();
        match &self.shown {
            None => frame(div().text_color(tokens.dim).child(text!("Reading it…"))),
            Some(shown) if shown.pieces.len() <= MOST_IN_FULL => {
                let pieces = 0..shown.pieces.len();
                let pieces = pieces.map(|index| self.piece((index, view.clone()), cx));
                frame(div().w_full().flex().flex_col().children(pieces))
            }
            Some(_) => {
                let piece = cx.processor(move |source: &mut Self, index, _, cx| {
                    source.piece((index, view.clone()), cx)
                });
                frame(
                    div()
                        .w_full()
                        .h(self.height)
                        .child(list(self.list.clone(), piece).size_full()),
                )
            }
        }
    }
}
