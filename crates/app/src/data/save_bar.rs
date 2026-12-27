//! Below the rows: what is not saved, what somebody else changed, and what there is to say.

use datawicket_core::connection::Environment;
use datawicket_ui::{ActiveTokens, Availability, Button, ButtonKind, FocusRing, Tokens, code_text};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Sizable,
    input::{Editor, GutterStyle},
};

use super::{
    DataView, Notice, Offer,
    conflict::{Clash, Conflict, Found, Pick},
    plan::{Plan, characters_in},
    resolving::Resolution,
    saving::Stage,
};
use crate::{
    actions::{Save, with_shortcut},
    console::count,
};

/// Statements in the question before a save.
pub const ASKED_ABOUT: usize = 5;
const LINE: Pixels = px(20.);
const MOST_LINES: usize = 6;
const BESIDE_TEXT: Pixels = px(40.);

impl DataView {
    pub(super) fn below_rows(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let conflict = self.conflict.as_ref().map(|it| self.conflict_card(it, cx));
        let notice = self.notice.as_ref().map(|it| notice(it, cx));
        let has_changes = !self.changes.is_empty() || self.saving.is_some();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .children(conflict)
            .children(notice)
            .when(has_changes, |below| below.child(self.save_bar(window, cx)))
    }

    fn save_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let name = self.known(cx).map(|known| known.face.name.clone());
        let changes = self.words_for(self.changes.count());
        let state = match self.saving.as_ref().map(|saving| saving.stage) {
            None | Some(Stage::Asking(_)) => "not saved yet",
            Some(Stage::Sent) => "being saved…",
            Some(Stage::Comparing) => "being compared…",
        };
        let on = name.map(|name| format!("{changes} on {name}"));
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(on.unwrap_or_else(|| changes.clone())),
            )
            .child(div().flex_none().text_color(tokens.muted).child(state));
        let line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(words)
            .child(self.discard_button(cx))
            .when(!self.locked(), |line| {
                line.child(self.save_button(&changes, (window, cx)))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(16.))
            .py(px(10.))
            .border_t_1()
            .border_color(tokens.line)
            .bg(tokens.raised)
            .child(line)
            .children(self.planned.problem().map(|it| self.plan_problem(it, cx)))
            .children(self.statements())
    }

    fn plan_problem(&self, problem: &SharedString, cx: &mut Context<Self>) -> Div {
        let words = div().min_w_0().text_color(cx.tokens().red);
        let again = Button::new("Try again")
            .availability(self.when_idle())
            .on_click(cx.listener(|view, _, window, cx| view.plan((window, cx))));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(words.child(problem.clone()))
            .child(again)
    }

    fn statements(&self) -> Option<Div> {
        let lines = self.planned.height(characters_in(self.width - BESIDE_TEXT));
        let height = match lines {
            0 => return None,
            1..=MOST_LINES => std::iter::repeat_n(LINE, lines).sum(),
            // Half a line shows that there is more.
            _ => std::iter::repeat_n(LINE, MOST_LINES).sum::<Pixels>() + LINE / 2.,
        };
        let text = Editor::new(&self.planned.text)
            .xsmall()
            .gutter_style(GutterStyle::default().with_gap(px(0.)))
            .readonly(true)
            .h(height)
            .appearance(false)
            .bordered(false)
            .line_height(LINE)
            .aria_label("What will be sent");
        let hidden = self.planned.hidden;
        let hidden = u64::try_from(hidden).unwrap_or(u64::MAX);
        let left_out = (hidden > 0).then(|| format!("and {}", count(hidden, "more statement")));
        Some(div().child(text).children(left_out))
    }

    fn when_idle(&self) -> Availability {
        match self.saving {
            Some(_) => Availability::Unavailable,
            None => Availability::Available,
        }
    }

    fn discard_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("Discard")
            .kind(ButtonKind::Quiet)
            .availability(self.when_idle())
            .on_click(cx.listener(|view, _, window, cx| {
                // Asks, because undo cannot bring it back.
                view.unless_unsaved(|_, _, cx| cx.notify(), (window, cx));
            }))
    }

    fn save_button(&self, changes: &str, (window, cx): (&Window, &mut Context<Self>)) -> Button {
        let label = match self.connection.writer.environment {
            Environment::Production => "Save on production".to_owned(),
            Environment::Staging | Environment::Development => format!("Save {changes}"),
        };
        let availability = match self.planned.plan {
            // What is there to read is about the changes before.
            Plan::Asking { .. } => Availability::Unavailable,
            Plan::Nothing | Plan::Shown(_) | Plan::Failed(_) => self.when_idle(),
        };
        with_shortcut(Button::new(label).kind(ButtonKind::Primary), &Save, window)
            .availability(availability)
            .on_click(cx.listener(|view, _, window, cx| view.save((window, cx))))
    }

    fn conflict_card(&self, conflict: &Conflict, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens().clone();
        let (title, words, buttons) = said_about(&conflict.found);
        let clashes = conflict.found.clashes().iter().enumerate();
        let clashes: Vec<_> = clashes
            .map(|clash| clash_row(clash, &conflict.found, cx))
            .collect();
        let buttons = buttons.iter().map(|(label, kind, resolution)| {
            let resolution = *resolution;
            Button::new(*label)
                .kind(*kind)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.resolve(resolution, (window, cx));
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(tokens.line)
            .bg(tokens.amber_background)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_color(tokens.muted).child(words)),
            )
            .children((!clashes.is_empty()).then(|| {
                div()
                    .id("clashes")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(clash_header(&tokens))
                    .children(clashes)
            }))
            .child(div().flex().justify_end().gap(px(8.)).children(buttons))
    }

    fn pick(&mut self, choice: (usize, Pick), cx: &mut Context<Self>) {
        if let Some(conflict) = &mut self.conflict {
            conflict.found.pick(choice);
            cx.notify();
        }
    }
}

type Choices = &'static [(&'static str, ButtonKind, Resolution)];

fn said_about(found: &Found) -> (&'static str, &'static str, Choices) {
    match found {
        Found::Gone => (
            "Somebody else deleted this row",
            "What you changed in it cannot be saved.",
            &[("Give up my change", ButtonKind::Primary, Resolution::Theirs)],
        ),
        Found::Changed { .. } => (
            "Somebody else changed this row",
            "Pick what each field should hold, and save again.",
            &[
                ("Give up my changes", ButtonKind::Quiet, Resolution::Theirs),
                ("Use what is picked", ButtonKind::Primary, Resolution::Mine),
            ],
        ),
        Found::ToDelete { .. } => (
            "Somebody else changed this row",
            "You were about to delete it.",
            &[
                ("Keep the row", ButtonKind::Primary, Resolution::Theirs),
                ("Delete it anyway", ButtonKind::Quiet, Resolution::Mine),
            ],
        ),
    }
}

const NAME_WIDTH: Pixels = px(160.);

fn clash_header(tokens: &Tokens) -> Div {
    let title = |words| div().flex_1().min_w_0().px(px(8.)).child(words);
    div()
        .flex()
        .gap(px(8.))
        .text_size(px(12.))
        .text_color(tokens.muted)
        .child(div().w(NAME_WIDTH).flex_none().child("Field"))
        .child(title("On the server now"))
        .child(title("Yours"))
}

fn clash_row((position, clash): (usize, &Clash), found: &Found, cx: &mut Context<DataView>) -> Div {
    let can_pick = matches!(found, Found::Changed { .. });
    let (now, mine) = clash.told_apart();
    let choice = |pick: Pick, text: SharedString, cx: &mut Context<DataView>| {
        let tokens = cx.tokens();
        let is_picked = can_pick && clash.pick == pick;
        let color = match is_picked {
            true => tokens.accent,
            false => tokens.line,
        };
        let id = match pick {
            Pick::Now => ("now", position),
            Pick::Mine => ("mine", position),
        };
        code_text(text)
            .id(id)
            .flex_1()
            .min_w_0()
            .truncate()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(color)
            .bg(tokens.background)
            .when(can_pick, |value| {
                value
                    .focus_ring(tokens)
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, _, cx| view.pick((position, pick), cx)))
            })
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(code_text(clash.name()).w(NAME_WIDTH).flex_none().truncate())
        .child(choice(Pick::Now, now, cx))
        .child(choice(Pick::Mine, mine, cx))
}

fn notice(notice: &Notice, cx: &mut Context<DataView>) -> AnyElement {
    let tokens = cx.tokens();
    let line = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(16.))
        .py(px(8.))
        .border_t_1()
        .border_color(tokens.line)
        .child(
            div()
                .id("notice")
                .flex_1()
                .min_w_0()
                .max_h(px(80.))
                .overflow_y_scroll()
                .text_color(tokens.muted)
                .child(notice.words.clone()),
        );
    let line = match notice.offer {
        Offer::Nothing => line,
        Offer::AllowWrites => line.child(
            Button::new("Allow writes in this tab")
                .on_click(cx.listener(|view, _, window, cx| view.toggle_access((window, cx)))),
        ),
    };
    line.into_any_element()
}
