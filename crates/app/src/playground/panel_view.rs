use std::ops::Range;

use datawicket_core::operation::Risk;
use datawicket_ui::{ActiveTokens, Button, IconName, Tokens, code_text};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Stateful, StatefulInteractiveElement, Styled, Window, accesskit::Role, div, px, relative,
    transparent_black, uniform_list,
};

use super::{
    operations::{Line, Performed},
    panel::{Back, OpenSelected, Opened, OperationsPanel, SelectAbove, SelectBelow, outcome},
};
use crate::console::{count, grouped, time_taken};

/// Laying out more of an operation's text than this would hold up the window.
const SOURCE_CHARACTERS: usize = 10_000;

impl OperationsPanel {
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let bar = div()
            .h(px(37.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .border_b_1()
            .border_color(tokens.line);
        let faint = |words| div().flex_none().text_color(tokens.muted).child(words);
        let Some(opened) = &self.opened else {
            let title = div().flex_1().font_weight(FontWeight::SEMIBOLD);
            let number =
                |number: usize, thing| count(u64::try_from(number).unwrap_or(u64::MAX), thing);
            let reads = number(self.operations.reads(), "read");
            let writes = number(self.operations.writes(), "write");
            return bar
                .child(title.child("Operations"))
                .child(faint(format!("{reads}, {writes}")));
        };
        let operation = self.operations.get(opened.operation);
        let name = operation.map(|operation| {
            let method = self.operations.method(operation.kind).unwrap_or_default();
            let target = self.operations.target(operation.kind).unwrap_or_default();
            format!("{method} {target}")
        });
        let done = operation.and_then(|operation| operation.done.as_ref());
        let back = Button::icon_only(IconName::Close, "Back to all operations")
            .shortcut("esc")
            .size(px(24.))
            .on_click(cx.listener(|panel, _, window, cx| panel.back((window, cx))));
        let title = code_text(name.unwrap_or_default()).font_weight(FontWeight::SEMIBOLD);
        bar.child(title.flex_1().min_w_0().truncate())
            .children(done.map(|done| faint(outcome(done))))
            .children(done.map(|done| faint(time_taken(done.took))))
            .child(back)
    }

    fn rows(
        &mut self,
        visible: Range<usize>,
        (window, cx): (&Window, &mut Context<Self>),
    ) -> Vec<Stateful<Div>> {
        let selected = self.selected_line();
        let has_keyboard = window.last_input_was_keyboard() && self.focus.is_focused(window);
        let lines = self.lines().get(visible.clone()).unwrap_or(&[]).to_vec();
        lines
            .into_iter()
            .zip(visible)
            .map(|(line, position)| {
                let row = self.row((line, position), cx);
                let tokens = cx.tokens();
                match selected == Some(position) {
                    false => row,
                    true if has_keyboard => row
                        .bg(tokens.selected)
                        .border_1()
                        .border_color(tokens.accent),
                    true => row.bg(tokens.selected),
                }
            })
            .collect()
    }

    fn row(&self, (line, position): (Line, usize), cx: &mut Context<Self>) -> Stateful<Div> {
        let tokens = cx.tokens();
        let row = div()
            .id(position)
            .role(Role::ListItem)
            .h(px(30.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .border_b_1()
            .border_color(tokens.line);
        let row = match line {
            Line::Operation(place) => self.operation((row, place), tokens),
            Line::More { kind, count } => {
                let row = row.border_color(transparent_black());
                self.more((row, kind, count), tokens)
            }
        };
        row.on_click(cx.listener(move |panel, _, window, cx| {
            panel.focus.focus(window, cx);
            panel.select(position, cx);
            panel.open_selected((window, cx));
        }))
    }

    fn operation(&self, (row, place): (Stateful<Div>, usize), tokens: &Tokens) -> Stateful<Div> {
        let Some(operation) = self.operations.get(place) else {
            return row;
        };
        let method = self.operations.method(operation.kind).unwrap_or_default();
        let method = code_text(method.to_owned()).flex_none().min_w(px(58.));
        let target = self.operations.target(operation.kind);
        let target = code_text(target.unwrap_or_default())
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(tokens.muted);
        let number = |text| code_text(text).flex_none().text_color(tokens.dim);
        let row = row.child(method).child(target);
        match &operation.done {
            Some(done) => row
                .child(number(outcome(done)))
                .child(number(time_taken(done.took)).min_w(px(44.)).text_right()),
            None if self.operations.has_ended() => row.child(
                div()
                    .flex_none()
                    .text_color(tokens.amber)
                    .child("Not finished"),
            ),
            None => row,
        }
    }

    fn more(
        &self,
        (row, kind, count): (Stateful<Div>, usize, usize),
        tokens: &Tokens,
    ) -> Stateful<Div> {
        let method = self.operations.method(kind).unwrap_or_default();
        let target = self.operations.target(kind).unwrap_or_default();
        row.gap(px(4.))
            .text_color(tokens.dim)
            .child(format!("{count} more"))
            .child(code_text(method.to_owned()))
            .children(
                (!target.is_empty())
                    .then(|| div().min_w_0().truncate().child(format!("on {target}"))),
            )
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.lines().len();
        let rows = cx.processor(|panel, visible, window, cx| panel.rows(visible, (window, cx)));
        let list = uniform_list("operations", count, rows)
            .size_full()
            .track_scroll(&self.scroll);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(list))
            .children(self.hint(cx.tokens()))
            .into_any_element()
    }

    fn hint(&self, tokens: &Tokens) -> Option<Div> {
        let (collection, times) = self.operations.repeated_lookups()?;
        Some(
            note(tokens)
                .text_color(tokens.amber)
                .child(format!(
                    "findOne ran {times} times on {collection}. Use $lookup or $in to read them all at once."
                )),
        )
    }

    fn opened_operation(&self, opened: &Opened, cx: &Context<Self>) -> Div {
        let tokens = cx.tokens();
        let operation = self.operations.get(opened.operation);
        let source = operation.map(|operation| match &operation.source {
            Some(source) => source.chars().take(SOURCE_CHARACTERS).collect(),
            None => "The text of this operation was not kept.".to_owned(),
        });
        let about = operation.and_then(|operation| self.missing(operation));
        let source = code_text(source.unwrap_or_default())
            .id("source")
            .flex_none()
            .max_h(relative(0.4))
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(12.))
            .line_height(px(20.))
            .border_b_1()
            .border_color(tokens.line);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(source)
            .children(about.map(|words| note(tokens).text_color(tokens.amber).child(words)))
            .child(div().flex_1().min_h_0().child(opened.returned.clone()))
    }

    /// What the tree does not show of what the operation gave the script.
    fn missing(&self, operation: &Performed) -> Option<String> {
        let Some(done) = &operation.done else {
            let words = match operation.risk {
                Risk::Read => "The run ended before this did.",
                Risk::Change | Risk::High => {
                    "The run ended before this did. It may have changed data."
                }
            };
            return self.operations.has_ended().then(|| words.to_owned());
        };
        let hidden = done.count.saturating_sub(done.kept);
        (hidden > 0).then(|| {
            let (kept, count) = (grouped(done.kept), grouped(done.count));
            format!("Shows {kept} of {count}. The others took too much memory to keep.")
        })
    }
}

impl Render for OperationsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.opened {
            Some(opened) => self.opened_operation(opened, cx).into_any_element(),
            None => self.list(cx),
        };
        let context = match self.opened {
            Some(_) => "Operations Opened",
            None => "Operations",
        };
        let panel = div()
            .key_context(context)
            .on_action(cx.listener(|panel, _: &SelectAbove, _, cx| panel.select_above(cx)))
            .on_action(cx.listener(|panel, _: &SelectBelow, _, cx| panel.select_below(cx)))
            .on_action(cx.listener(|panel, _: &OpenSelected, window, cx| {
                panel.open_selected((window, cx));
            }))
            .on_action(cx.listener(|panel, _: &Back, window, cx| panel.back((window, cx))));
        panel
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(content)
    }
}

fn note(tokens: &Tokens) -> Div {
    div()
        .flex_none()
        .px(px(16.))
        .py(px(8.))
        .border_t_1()
        .border_color(tokens.line)
}
