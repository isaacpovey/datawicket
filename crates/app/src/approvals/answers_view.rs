use datawicket_core::connection::Environment;
use datawicket_ui::{ActiveTokens, Availability, Button, ButtonKind, CONTROL_HEIGHT, IconName};
use gpui::{
    Action, App, Context, Div, InteractiveElement, ParentElement, SharedString, Styled, Text,
    Window, div, px, text,
};
use gpui_component::input::Input;

use super::{
    Reject, RunOnce,
    request::{Choice, Place, Request, Stage},
    source_view::End,
    words::covers,
};
use crate::{
    actions::shortcut_in,
    console::{grouped, sentence},
};

impl Request {
    fn button(&self, (label, choice): (SharedString, Choice), cx: &Context<Self>) -> Button {
        Button::new(label)
            .availability(match self.can(choice, cx) {
                true => Availability::Available,
                false => Availability::Unavailable,
            })
            .on_click(cx.listener(move |request, _, _, cx| request.choose(choice, cx)))
    }

    fn with_shortcut(&self, (button, action): (Button, &dyn Action), window: &Window) -> Button {
        match shortcut_in(&self.keyboard, action, window) {
            Some(shortcut) => button.shortcut(shortcut),
            None => button,
        }
    }

    fn buttons(&self, (window, cx): (&Window, &Context<Self>)) -> Div {
        let environment = self.question.request.connection.environment;
        let run = match environment {
            Environment::Production => "Run once on production",
            Environment::Staging | Environment::Development => "Run once",
        };
        let reject = self.button(("Reject".into(), Choice::Reject), cx);
        let reject = self.with_shortcut((reject.kind(ButtonKind::Danger), &Reject), window);
        let run = self.button((run.into(), Choice::RunOnce), cx);
        let run = self.with_shortcut((run.kind(ButtonKind::Primary), &RunOnce), window);
        let named = |(name, button): (&'static str, Button)| {
            let shown = div().flex_none().debug_selector(|| name.to_owned());
            shown.child(button)
        };
        let run = named(("run once", run));
        // Each keeps its width. Without room beside the others it gets a row of its own.
        let buttons = div().flex().flex_wrap().items_center().gap(px(8.));
        let buttons = buttons.child(named(("reject", reject)));
        match self.place {
            Place::SmallWindow => buttons.child(div().flex_1()).child(run),
            Place::Page => {
                let hour = self.for_an_hour(cx).map(|label| {
                    let hour = self.button((label.into(), Choice::AllowForAnHour), cx);
                    named(("allow for an hour", hour.icon(IconName::Clock)))
                });
                let note = div().flex_1().min_w(px(120.)).child(
                    Input::new(&self.note)
                        .aria_label("Tell the agent why")
                        .h(CONTROL_HEIGHT),
                );
                buttons.child(note).children(hour).child(run)
            }
        }
    }

    /// Stays beside the buttons, however long what is above it gets.
    pub(super) fn footer(&self, (window, cx): (&Window, &Context<Self>)) -> Option<Div> {
        let tokens = cx.tokens();
        let small = |words: Text| div().text_size(px(12.)).line_height(px(18.)).child(words);
        let content = match self.stage {
            Stage::Ended(_) => return self.again(cx),
            Stage::Answering => div().child(small(text!("Sending your answer…"))),
            Stage::NotWaiting => div()
                .child(small(text!(
                    "It is not waiting any more. What came of it shows here."
                )))
                .children(self.again(cx)),
            Stage::Waiting => {
                let question = &self.question;
                let too_long = match self.too_long_by(cx) {
                    0 => None,
                    by => Some(format!(
                        "The note is too long by {} characters.",
                        grouped(u64::try_from(by).unwrap_or(u64::MAX))
                    )),
                };
                let unread = (self.source.read(cx).end() == End::NotSeen)
                    .then(|| "Scroll to the end of the source to run it.".to_owned());
                let hints = unread.into_iter().chain(too_long);
                let hints = hints.enumerate();
                let hints = hints.map(|(index, hint)| text!(id = ("hint", index), hint));
                let hints = hints.map(|hint| small(hint).text_color(tokens.amber));
                let covers = covers((question.risk, question.moment));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(small(text!(covers)).text_color(tokens.muted))
                    .children(hints)
                    .child(self.buttons((window, cx)))
            }
        };
        let trouble = self.trouble.as_deref().map(|trouble| {
            div()
                .pb(px(8.))
                .text_color(tokens.red)
                .child(text!(sentence(trouble)))
        });
        Some(div().children(trouble).child(content))
    }

    fn again(&self, cx: &App) -> Option<Div> {
        let again = self.asked_again(cx)?;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_1().child(text!(
                    "While it ran, it came to something that needs your approval too."
                )))
                .child(Button::new("Look at it").on_click(move |_, _, cx| super::open(again, cx))),
        )
    }
}
