use datawicket_link::BRIDGE_NAME;
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, CONTROL_RADIUS, FIELD_RADIUS, Progress, StatusRow, code_text,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::{
    CloseGuide, GUIDE_CONTEXT, SelectNext, SelectPrevious,
    guide::Guide,
    installing::{Installer, Step},
    recipes::{Program, Recipe},
};

/// What the dialog and the edge of the window take from the height for a question.
const AROUND: Pixels = px(120.);
/// Two lines for each press of an arrow.
const STEP: Pixels = px(40.);

fn has_question(installers: &[Installer; 3]) -> bool {
    installers.iter().any(|it| it.step.is_question())
}

fn in_view(installers: &[Installer; 3]) -> impl Iterator<Item = &Installer> {
    let asks = has_question(installers);
    let shown = installers.iter();
    shown.filter(move |it| !asks || it.step.is_question())
}

fn section((installer, guide): (&Installer, &Guide), cx: &Context<Guide>) -> Stateful<Div> {
    let recipe = &installer.recipe;
    div()
        .id(recipe.program.name())
        .min_h_0()
        .pt(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(heading((recipe, guide), cx))
        .child(code_box(recipe.text.clone(), cx).flex_shrink_0())
        .children(outcome(installer, cx))
}

fn heading((recipe, guide): (&Recipe, &Guide), cx: &Context<Guide>) -> Div {
    let program = recipe.program;
    let install = Button::new("Install")
        .debug_selector(|| format!("Install {}", program.name()))
        // Still a button, or the keyboard would lose its place.
        .when(!guide.can_look(), |button| button.opacity(0.5))
        .on_click(cx.listener(move |guide, _, _, cx| guide.look(program, cx)));
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().font_weight(FontWeight::MEDIUM).child(program.name()))
        .child(
            div()
                .flex_1()
                .text_size(px(12.))
                .text_color(cx.tokens().muted)
                .child(recipe.hint),
        )
        .child(copy(("Copy", recipe.text.clone())))
        .child(install)
}

fn outcome(installer: &Installer, cx: &Context<Guide>) -> Option<AnyElement> {
    let program = installer.recipe.program;
    let name = program.name();
    let row = |words: String, progress| StatusRow::new(words, progress).into_any_element();
    let shown = match &installer.step {
        Step::Ready => return None,
        Step::Looking => row(
            format!("Looking at how {name} is set up…"),
            Progress::Waiting,
        ),
        Step::Installing => row(format!("Installing in {name}…"), Progress::Waiting),
        Step::AlreadyInstalled => row(
            format!("Already installed. {name} starts this copy of DataWicket."),
            Progress::Done,
        ),
        Step::Installed => row(
            format!("Installed. Start {name} again to use it."),
            Progress::Done,
        ),
        Step::NotFound => div()
            .text_color(cx.tokens().amber)
            .child(format!(
                "{name} was not found where programs usually are, so DataWicket cannot do it. \
                 Copy the command and run it in a terminal instead."
            ))
            .into_any_element(),
        Step::Asks { change, .. } => {
            let whole = to_read((change.description.clone(), &installer.read), cx);
            asks((program, whole), cx).into_any_element()
        }
        Step::Failed(reason) => {
            let reason = to_read((reason.clone(), &installer.read), cx);
            failed((program, reason), cx).into_any_element()
        }
        Step::NotPutBack { words, entry } => {
            let words = to_read((words.clone(), &installer.read), cx);
            not_put_back((program, words, entry), cx).into_any_element()
        }
    };
    Some(shown)
}

fn asks((program, whole): (Program, Div), cx: &Context<Guide>) -> Div {
    let cancel = put_away(("Cancel", program), cx);
    let agree = Button::new("Make this change")
        .kind(ButtonKind::Primary)
        .debug_selector(|| "Make this change".to_owned())
        .on_click(cx.listener(move |guide, _, window, cx| guide.install(program, (window, cx))));
    panel(cx)
        .child(format!(
            "This is all that Install does to {}:",
            program.name()
        ))
        .child(whole)
        .child(buttons([cancel, agree]))
}

fn failed((program, reason): (Program, Div), cx: &Context<Guide>) -> Div {
    let name = program.name();
    panel(cx)
        .child(div().text_color(cx.tokens().red).child(format!(
            "DataWicket could not be installed in {name}. You can still copy the command above."
        )))
        .child(reason)
        .child(buttons([put_away(("Close", program), cx)]))
}

fn not_put_back((program, words, entry): (Program, Div, &str), cx: &Context<Guide>) -> Div {
    let name = program.name();
    panel(cx)
        .child(div().text_color(cx.tokens().red).child(format!(
            "Installing failed, and {name} has lost what its settings said before. This is the \
             only copy, so keep it before you close this."
        )))
        .child(words)
        .child(buttons([
            copy(("Copy the old entry", entry.to_owned().into())),
            put_away(("I have it, close", program), cx),
        ]))
}

fn panel(cx: &Context<Guide>) -> Div {
    div()
        .min_h_0()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .rounded(CONTROL_RADIUS)
        .bg(cx.tokens().raised)
}

fn buttons<const COUNT: usize>(all: [Button; COUNT]) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .justify_end()
        .gap(px(8.))
        .children(all)
}

fn put_away((label, program): (&'static str, Program), cx: &Context<Guide>) -> Button {
    Button::new(label)
        .debug_selector(|| label.to_owned())
        .on_click(cx.listener(move |guide, _, window, cx| guide.put_away(program, (window, cx))))
}

fn copy((label, text): (&'static str, SharedString)) -> Button {
    Button::new(label)
        .debug_selector(|| label.to_owned())
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        })
}

/// Gives way when the window has no room for all of it, and says so with a scrollbar.
fn to_read((text, read): (String, &ScrollHandle), cx: &Context<Guide>) -> Div {
    let text = code_box(text.into(), cx)
        .id("to read")
        // Room for the bar.
        .pr(px(18.))
        .overflow_y_scroll()
        .track_scroll(read);
    let bar = Scrollbar::vertical(read)
        .mode(ScrollbarMode::Always)
        .styles(|styles| styles.track(|track| track.bg(transparent_black())));
    div()
        .relative()
        .min_h_0()
        .flex()
        .flex_col()
        .child(text)
        .child(div().absolute().inset_0().child(bar))
}

fn code_box(text: SharedString, cx: &Context<Guide>) -> Div {
    let tokens = cx.tokens();
    code_text(text)
        .p(px(10.))
        .rounded(FIELD_RADIUS)
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.background)
}

impl Render for Guide {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().height - AROUND;
        let content = match &self.installers {
            Some(installers) => div()
                .flex()
                .flex_col()
                .when(has_question(installers), |guide| guide.max_h(room))
                .child(
                    div()
                        .text_color(cx.tokens().muted)
                        .child(match self.is_quitting {
                            true => "DataWicket quits when this is done.",
                            false => "The first time it uses your databases, DataWicket asks you what it can see.",
                        }),
                )
                .children(in_view(installers).map(|installer| section((installer, self), cx))),
            None => div().child(format!(
                "{BRIDGE_NAME} is missing next to this copy of DataWicket, so agents cannot connect to it. Install DataWicket again."
            )),
        };
        content
            .track_focus(&self.focus_handle(cx))
            .key_context(GUIDE_CONTEXT)
            .on_action(cx.listener(|guide, _: &CloseGuide, window, cx| guide.close((window, cx))))
            .on_action(cx.listener(|guide, _: &SelectPrevious, _, cx| guide.read_on(-STEP, cx)))
            .on_action(cx.listener(|guide, _: &SelectNext, _, cx| guide.read_on(STEP, cx)))
    }
}
