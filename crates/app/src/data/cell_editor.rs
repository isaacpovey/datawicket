//! Stands in the place of a value while somebody changes it.

use datawicket_core::value::Value;
use datawicket_ui::{ActiveTokens, Button, ButtonKind, Tokens, code_text};
use gpui::{
    Anchor, AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, anchored, deferred, div, prelude::FluentBuilder, px, uniform_list,
};
use gpui_component::{
    ActiveTheme, ThemeStyled,
    calendar::{Calendar, CalendarEvent, CalendarState, Date},
    input::{Editor, EditorState, Input, InputEvent, InputState},
};

use super::{
    keys::{CHOICES, EDITOR, FinishEdit},
    typed::{Kind, TypedError},
};
use crate::{
    actions::CancelEdit,
    console::sentence,
    grid::{is_no_value, one_line},
    search_list::{SelectNext, SelectPrevious, Step},
};

const CHOICE_HEIGHT: Pixels = px(28.);
const MOST_CHOICES: usize = 8;
/// Of a date at the start of a text.
const DATE_LENGTH: usize = "2026-12-23".len();

#[derive(Debug, Clone, PartialEq)]
pub enum EditorEvent {
    Done(Value),
    /// Leaves the value as it was.
    Unchanged,
}

impl EventEmitter<EditorEvent> for CellEditor {}

pub struct CellEditor {
    kind: Kind,
    started_with: String,
    /// Whether it had no text because it had no value.
    was_null: bool,
    touched: bool,
    body: Body,
    problem: Option<Problem>,
    _changes: Vec<Subscription>,
}

/// A value as text, to change it.
pub struct Typed {
    kind: Kind,
    text: String,
    was_null: bool,
}

impl Typed {
    pub fn of(kind: Kind, value: &Value) -> Result<Self, TypedError> {
        Ok(Self {
            text: kind.text(value)?,
            was_null: *value == Value::Null || is_no_value(value),
            kind,
        })
    }
}

enum Body {
    Line(Entity<InputState>),
    /// A line with a calendar below it.
    Day(Entity<InputState>, Entity<CalendarState>),
    Lines(Entity<EditorState>),
    Choices(Choices),
}

struct Choices {
    labels: Vec<String>,
    selected: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

struct Problem {
    text: String,
    words: SharedString,
}

type InWindow<'a, 'b> = (&'a mut Window, &'a mut Context<'b, CellEditor>);

impl CellEditor {
    pub fn new(typed: Typed, (window, cx): InWindow<'_, '_>) -> Self {
        let Typed {
            kind,
            text,
            was_null,
        } = typed;
        let mut changes = Vec::new();
        let has_lines = kind.grammar().is_some() || text.contains('\n');
        let body = match kind.choices() {
            Some(labels) => Body::choices((labels, &text), cx),
            None if has_lines => lines((&kind, &text), &mut changes, (window, cx)),
            None => line((&kind, &text), &mut changes, (window, cx)),
        };
        Self {
            was_null,
            kind,
            started_with: text,
            touched: false,
            body,
            problem: None,
            _changes: changes,
        }
    }

    #[cfg(test)]
    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref().map(|problem| &problem.words)
    }

    pub fn text(&self, cx: &App) -> String {
        match &self.body {
            Body::Line(input) | Body::Day(input, _) => input.read(cx).value().to_string(),
            Body::Lines(editor) => editor.read(cx).text().to_string(),
            Body::Choices(choices) => {
                let label = choices.labels.get(choices.selected);
                label.cloned().unwrap_or_default()
            }
        }
    }

    fn is_unchanged(&self, text: &str) -> bool {
        match self.was_null {
            true => !self.touched,
            false => text == self.started_with,
        }
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.result(cx) {
            cx.emit(event);
        }
    }

    /// `None` when the text is not a value of this type, which it then says.
    pub fn result(&mut self, cx: &mut Context<Self>) -> Option<EditorEvent> {
        let text = self.text(cx);
        if self.is_unchanged(&text) {
            return Some(EditorEvent::Unchanged);
        }
        match self.kind.read(&text) {
            Ok(value) => Some(EditorEvent::Done(value)),
            Err(error) => {
                self.refuse(sentence(&error.to_string()).into(), cx);
                None
            }
        }
    }

    /// Says why this text cannot be taken, until it is another one.
    pub fn refuse(&mut self, words: SharedString, cx: &mut Context<Self>) {
        let text = self.text(cx);
        self.problem = Some(Problem { text, words });
        cx.notify();
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.touched = true;
        // Return is reported as a change of the text too.
        let text = self.text(cx);
        self.problem.take_if(|problem| problem.text != text);
        cx.notify();
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Body::Choices(choices) = &mut self.body else {
            return;
        };
        self.touched = true;
        let last = choices.labels.len().saturating_sub(1);
        choices.selected = match step {
            Step::Next => (choices.selected + 1).min(last),
            Step::Previous => choices.selected.saturating_sub(1),
        };
        choices
            .scroll
            .scroll_to_item(choices.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Body::Choices(choices) = &mut self.body {
            choices.selected = position;
            self.touched = true;
            self.finish(cx);
        }
    }

    fn below(&self, cx: &mut Context<Self>) -> Option<Div> {
        let problem = self.problem.as_ref().map(|problem| {
            let next = "Correct it, or press Esc to keep the value there was.";
            div()
                .px(px(10.))
                .py(px(6.))
                .child(
                    div()
                        .text_color(cx.tokens().red)
                        .child(problem.words.clone()),
                )
                .child(div().text_color(cx.tokens().muted).child(next))
        });
        let content = match &self.body {
            // Its color is not that of the frame.
            Body::Line(_) => return problem.map(|problem| div().child(problem)),
            Body::Day(_, calendar) => div().p(px(8.)).child(Calendar::new(calendar).border_0()),
            Body::Lines(editor) => lines_view(editor, cx),
            Body::Choices(choices) => choices_view(choices, cx),
        };
        Some(content.children(problem))
    }
}

impl Body {
    /// Starts at the first when nothing fits what is there.
    fn choices((labels, text): (Vec<String>, &str), cx: &mut Context<CellEditor>) -> Self {
        let selected = labels.iter().position(|it| it == text).unwrap_or(0);
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(selected, ScrollStrategy::Center);
        Self::Choices(Choices {
            labels,
            selected,
            scroll,
            focus: cx.focus_handle(),
        })
    }
}

fn line(
    (kind, text): (&Kind, &str),
    changes: &mut Vec<Subscription>,
    (window, cx): InWindow<'_, '_>,
) -> Body {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text.to_owned()));
    changes.push(cx.subscribe(&input, |editor, _, event, cx| match event {
        InputEvent::Change => editor.typed(cx),
        InputEvent::PressEnter { .. } => editor.finish(cx),
        InputEvent::Focus | InputEvent::Blur => {}
    }));
    input.update(cx, |input, cx| input.select_all(window, cx));
    if !matches!(kind, Kind::Date | Kind::Timestamp | Kind::TimestampTz) {
        return Body::Line(input);
    }
    let day = text.get(..DATE_LENGTH).and_then(|day| day.parse().ok());
    let calendar = cx.new(|cx| {
        let mut calendar = CalendarState::new(window, cx);
        calendar.set_date(Date::Single(day), window, cx);
        calendar
    });
    let typed = input.clone();
    let has_time = !matches!(kind, Kind::Date);
    let picks = cx.subscribe_in(&calendar, window, move |_, _, event, window, cx| {
        let CalendarEvent::Selected(Date::Single(Some(day))) = event else {
            return;
        };
        let day = day.to_string();
        typed.update(cx, |input, cx| {
            let before = input.value();
            let time = match before.get(DATE_LENGTH..) {
                Some(time) if !time.is_empty() => time,
                _ if has_time => " 00:00:00",
                _ => "",
            };
            input.set_value(format!("{day}{time}"), window, cx);
            input.focus(window, cx);
        });
    });
    changes.push(picks);
    Body::Day(input, calendar)
}

fn lines(
    (kind, text): (&Kind, &str),
    changes: &mut Vec<Subscription>,
    (window, cx): InWindow<'_, '_>,
) -> Body {
    let editor = cx.new(|cx| {
        EditorState::new(window, cx)
            .language(kind.grammar().unwrap_or("text"))
            .line_number(false)
            .folding(false)
            .indent_guides(false)
            .soft_wrap(true)
            .default_value(text.to_owned())
    });
    changes.push(cx.subscribe(&editor, |editor, _, event, cx| match event {
        InputEvent::Change => editor.typed(cx),
        InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
    }));
    Body::Lines(editor)
}

fn lines_view(editor: &Entity<EditorState>, cx: &mut Context<CellEditor>) -> Div {
    let text = Editor::new(editor)
        .h(px(260.))
        .appearance(false)
        .bordered(false)
        .line_height(px(20.))
        .aria_label("Value");
    let finish = Button::new("Done")
        .kind(ButtonKind::Primary)
        .shortcut("⌘↵")
        .on_click(cx.listener(|editor, _, _, cx| editor.finish(cx)));
    let give_up = Button::new("Cancel")
        .kind(ButtonKind::Quiet)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Unchanged)));
    let buttons = div()
        .flex()
        .justify_end()
        .gap(px(8.))
        .p(px(8.))
        .border_t_1()
        .border_color(cx.tokens().line)
        .child(give_up)
        .child(finish);
    div().w(px(520.)).child(text).child(buttons)
}

fn choices_view(choices: &Choices, cx: &mut Context<CellEditor>) -> Div {
    let labels: Vec<_> = choices.labels.iter().map(|it| one_line(it)).collect();
    let (count, selected) = (labels.len(), choices.selected);
    let rows = cx.processor(move |_, visible: std::ops::Range<usize>, _, cx| {
        let shown = visible.filter_map(|position| Some((position, labels.get(position)?.clone())));
        shown
            .map(|(position, label)| {
                let chosen = position == selected;
                code_text(label)
                    .id(position)
                    .w_full()
                    .h(CHOICE_HEIGHT)
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .when(chosen, |row| row.bg(cx.tokens().selected))
                    .on_click(cx.listener(move |editor, _, _, cx| editor.choose(position, cx)))
            })
            .collect::<Vec<_>>()
    });
    let height: Pixels = std::iter::repeat_n(CHOICE_HEIGHT, count.min(MOST_CHOICES)).sum();
    let list = uniform_list("choices", count, rows).track_scroll(&choices.scroll);
    div()
        .min_w(px(180.))
        .p(px(5.))
        .child(list.h(height).w(px(220.)))
}

fn under(content: Div, tokens: &Tokens, cx: &App) -> AnyElement {
    let frame = content
        .occlude()
        .popover_style(cx)
        .font_family(cx.theme().font_family.clone())
        .text_size(px(13.))
        .rounded(px(9.))
        .border_1()
        .border_color(tokens.strong_line);
    let place = anchored()
        .anchor(Anchor::TopLeft)
        .snap_to_window_with_margin(px(8.))
        .child(div().pt(px(2.)).child(frame));
    // The place itself is below the line it belongs to.
    div()
        .absolute()
        .top_full()
        .left_0()
        .child(deferred(place).with_priority(1))
        .into_any_element()
}

impl Focusable for CellEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.body {
            Body::Line(input) | Body::Day(input, _) => input.focus_handle(cx),
            Body::Lines(editor) => editor.focus_handle(cx),
            Body::Choices(choices) => choices.focus.clone(),
        }
    }
}

impl Render for CellEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens().clone();
        let below = self.below(cx).map(|content| under(content, &tokens, cx));
        let place = div()
            .relative()
            .size_full()
            .flex()
            .items_center()
            .border_1()
            .border_color(tokens.accent)
            .bg(tokens.background)
            .on_action(cx.listener(|editor, _: &FinishEdit, _, cx| editor.finish(cx)))
            .on_action(cx.listener(|_, _: &CancelEdit, _, cx| cx.emit(EditorEvent::Unchanged)));
        let place = match &self.body {
            Body::Line(input) | Body::Day(input, _) => place.key_context(EDITOR).child(
                Input::new(input)
                    .appearance(false)
                    .bordered(false)
                    .h_full()
                    .aria_label("Value"),
            ),
            Body::Lines(_) => place
                .key_context(EDITOR)
                .px(px(10.))
                .child(code_text("…").text_color(tokens.dim)),
            Body::Choices(choices) => place
                .key_context(CHOICES)
                .track_focus(&choices.focus)
                .on_action(cx.listener(|editor, _: &SelectNext, _, cx| {
                    editor.step(Step::Next, cx);
                }))
                .on_action(cx.listener(|editor, _: &SelectPrevious, _, cx| {
                    editor.step(Step::Previous, cx);
                }))
                .px(px(10.))
                .child(code_text(one_line(&self.started_with))),
        };
        place.children(below)
    }
}
