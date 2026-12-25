use std::ops::Range;

use datawicket_ui::{ActiveTokens, Icon, IconName, Tokens, code_text};
use gpui::{
    AnyView, Context, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, accesskit::Role, div, prelude::FluentBuilder, px, transparent_black, uniform_list,
};
use gpui_component::menu::{ContextMenuExt, ShowContextMenu};

use super::{
    Tree, TreeEvent,
    copied::Part,
    keys::{CONTEXT, CopyPart, FoldUp, StepLine, Unfold, UnfoldEverythingBelow, copy_menu},
    outline::{Fold, Line, LineKind, NodePath},
    words::{LineText, line_text},
};
use crate::{
    actions::{CopyCells, CopyCellsAs, OpenRow, ShowDetails},
    grid::Paint,
};

const LINE_HEIGHT: Pixels = px(24.);
const INDENT: f32 = 18.;
/// Further in, the lines would leave the view.
const DEEPEST_INDENT: u16 = 24;
/// How many lines before the end more documents are asked for.
const LINES_AHEAD: usize = 60;

impl Tree {
    fn has_keyboard(&self, window: &Window) -> bool {
        window.last_input_was_keyboard() && self.focus.is_focused(window)
    }

    fn lines(
        &self,
        visible: Range<usize>,
        (window, cx): (&Window, &mut Context<Self>),
    ) -> Vec<Stateful<Div>> {
        let first = visible.start;
        if visible.end + LINES_AHEAD >= self.outline.line_count(self.root.value()) {
            cx.emit(TreeEvent::NearEnd);
        }
        let selected_border = if self.has_keyboard(window) {
            cx.tokens().accent
        } else {
            transparent_black()
        };
        let lines = self.outline.lines(self.root.value(), visible);
        lines
            .into_iter()
            .enumerate()
            .filter_map(|(position, line)| {
                let text = line_text((self.root.value(), self.outline.notation()), &line)?;
                let is_selected =
                    line.kind != LineKind::End && self.selected.as_ref() == Some(&line.path);
                let element = self.line((first + position, line), (text, cx));
                Some(element.when(is_selected, |element| {
                    let element = element.bg(cx.tokens().selected);
                    element.border_color(selected_border).aria_selected(true)
                }))
            })
            .collect()
    }

    fn line(
        &self,
        (position, line): (usize, Line),
        (text, cx): (LineText, &mut Context<Self>),
    ) -> Stateful<Div> {
        let tokens = cx.tokens();
        let chevron = self.chevron(&line, cx);
        let on_press = line.path.clone();
        let paint = self.paint(&line.path);
        let editor = self.editor.as_ref().filter(|(path, _)| *path == line.path);
        let words = match editor {
            Some((_, editor)) => with_editor(text, (editor.clone(), tokens)),
            None => words(text, (paint, tokens)),
        };
        div()
            .id(position)
            .role(Role::TreeItem)
            .h(LINE_HEIGHT)
            .w_full()
            .flex()
            .items_center()
            .pl(px(15.) + self.indent(&line.path))
            .pr(px(16.))
            .border_1()
            .border_color(transparent_black())
            .child(chevron)
            .when_some(paint.colors(tokens), |line, (_, background)| {
                line.bg(background)
            })
            .child(words)
            // Before the menu for the selected line opens.
            .capture_any_mouse_down(
                cx.listener(move |tree, event: &MouseDownEvent, window, cx| {
                    if matches!(event.button, MouseButton::Left | MouseButton::Right) {
                        tree.focus.focus(window, cx);
                        tree.select(on_press.clone(), cx);
                    }
                    if event.button == MouseButton::Left && event.click_count == 2 {
                        cx.emit(TreeEvent::Edit);
                    }
                }),
            )
    }

    fn paint(&self, NodePath(path): &NodePath) -> Paint {
        let Some((document, inside)) = path.split_first() else {
            return Paint::Plain;
        };
        let mark = self.marks.get(document);
        mark.map_or(Paint::Plain, |mark| {
            // A document is a row with one column.
            mark.paint(&[&[0], inside].concat())
        })
    }

    fn indent(&self, path: &NodePath) -> Pixels {
        let root = NodePath::default();
        let hidden = usize::from(!self.outline.has_line(self.root.value(), &root));
        let depth = path.0.len().saturating_sub(hidden);
        let steps = u16::try_from(depth).map_or(DEEPEST_INDENT, |it| it.min(DEEPEST_INDENT));
        px(INDENT * f32::from(steps))
    }

    fn chevron(&self, line: &Line, cx: &mut Context<Self>) -> Div {
        let place = div()
            .w(px(INDENT))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .text_color(cx.tokens().dim);
        let icon = match line.kind {
            LineKind::End | LineKind::Value(Fold::None) => return place,
            LineKind::Value(Fold::Closed) => IconName::ChevronRight,
            LineKind::Value(Fold::Open) => IconName::ChevronDown,
        };
        let path = line.path.clone();
        place.child(Icon::from(icon).size(px(12.))).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |tree, _, _, cx| tree.toggle(&path, cx)),
        )
    }

    fn with_actions(element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|tree, step: &StepLine, _, cx| tree.step(step.0, cx)))
            .on_action(cx.listener(|tree, _: &Unfold, _, cx| tree.unfold(cx)))
            .on_action(cx.listener(|tree, _: &UnfoldEverythingBelow, _, cx| {
                tree.unfold_everything_below(cx);
            }))
            .on_action(cx.listener(|tree, _: &FoldUp, _, cx| tree.fold_up(cx)))
            .on_action(cx.listener(|tree, _: &CopyCells, _, cx| tree.copy(Part::Value, cx)))
            .on_action(cx.listener(|tree, part: &CopyPart, _, cx| tree.copy(part.0, cx)))
            .on_action(|_: &CopyCellsAs, window, cx| {
                window.dispatch_action(Box::new(ShowContextMenu), cx);
            })
            .on_action(|_: &OpenRow, window, cx| {
                window.dispatch_action(Box::new(ShowDetails), cx);
            })
    }
}

fn field_name(name: SharedString, tokens: &Tokens) -> Div {
    let name = div().min_w_0().truncate().child(name);
    div()
        .max_w(gpui::relative(0.5))
        .flex_none()
        .flex()
        .child(name)
        .child(div().flex_none().text_color(tokens.muted).child(":\u{a0}"))
}

fn with_editor(text: LineText, (editor, tokens): (AnyView, &Tokens)) -> Div {
    let place = div().flex_1().min_w(px(160.)).h_full().child(editor);
    code_text("")
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .children(text.name.map(|name| field_name(name, tokens)))
        .child(place)
}

fn words(text: LineText, (change, tokens): (Paint, &Tokens)) -> Div {
    let LineText {
        name,
        value,
        paint,
        note,
    } = text;
    let name = name.map(|name| field_name(name, tokens));
    let color = match change.colors(tokens) {
        Some((color, _)) => color,
        None => paint.color(tokens),
    };
    let note = note.map(|note| {
        code_text(note)
            .flex_none()
            .ml(px(14.))
            .text_size(px(11.5))
            .text_color(tokens.dim)
    });
    code_text("")
        .flex_1()
        .min_w_0()
        .flex()
        .children(name)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(color)
                .when(change == Paint::Deleted, Styled::line_through)
                .child(value),
        )
        .children(note)
}

fn problem_line(problem: SharedString, tokens: &Tokens) -> Div {
    div()
        .flex_none()
        .px(px(16.))
        .py(px(6.))
        .border_t_1()
        .border_color(tokens.line)
        .text_color(tokens.amber)
        .child(problem)
}

impl Render for Tree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let needs_border = self.has_keyboard(window) && self.selected.is_none();
        let count = self.outline.line_count(self.root.value());
        let lines = cx.processor(|tree, visible, window, cx| tree.lines(visible, (window, cx)));
        let list = uniform_list("lines", count, lines)
            .size_full()
            .track_scroll(&self.scroll);
        let problem = self.problem.clone();
        let problem = problem.map(|problem| problem_line(problem, tokens));
        let shown = cx.entity();
        let tree = div()
            .id("tree")
            .role(Role::Tree)
            .aria_label("Documents")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .py(px(8.))
            .border_1()
            .border_color(if needs_border {
                tokens.accent
            } else {
                transparent_black()
            })
            .child(list)
            .context_menu(move |menu, _, cx| {
                let tree = shown.read(cx);
                let menu = copy_menu(menu, tree);
                match &tree.more_in_menu {
                    Some(more) => more(menu, cx),
                    None => menu,
                }
            });
        // What is typed in an editor must not act on documents.
        let is_typing = self.editor.is_some() && !self.focus.is_focused(window);
        Self::with_actions(div(), cx)
            .key_context(match is_typing {
                true => "TreeWithEditor",
                false => CONTEXT,
            })
            .size_full()
            .flex()
            .flex_col()
            .child(tree)
            .children(problem)
    }
}
