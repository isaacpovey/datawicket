use std::rc::Rc;

use datawicket_core::{
    connection::Environment,
    engine::Prepared,
    operation::{Operation, Risk, Trait},
};
use datawicket_ui::{ActiveTokens, code_text};
use gpui::{App, Context, Div, ParentElement, Styled, Window, div, px};
use gpui_component::{WindowExt, dialog::DialogId};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{Console, access::Access};

const DANGERS_SHOWN: usize = 5;
const SUMMARY_CHARACTERS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The gate refuses changes anyway, or this is not production.
    None,
    BeforeChanges,
}

impl Question {
    pub fn about((access, environment): (Access, Environment)) -> Self {
        match (access, environment) {
            (Access::Writable, Environment::Production) => Self::BeforeChanges,
            (Access::ReadOnly, _) | (_, Environment::Staging | Environment::Development) => {
                Self::None
            }
        }
    }
}

/// Something that is about to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Danger {
    summary: String,
    /// Why it is more than an everyday change.
    reasons: Vec<&'static str>,
}

impl Danger {
    fn of(operation: &Operation) -> Self {
        Self {
            // It can name every table there is.
            summary: operation.summary.chars().take(SUMMARY_CHARACTERS).collect(),
            reasons: operation.traits.iter().copied().map(reason).collect(),
        }
    }

    #[cfg(test)]
    pub fn new(summary: &str, facts: &[Trait]) -> Self {
        Self {
            summary: summary.to_owned(),
            reasons: facts.iter().copied().map(reason).collect(),
        }
    }

    fn unnamed(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            reasons: vec![],
        }
    }
}

fn reason(fact: Trait) -> &'static str {
    match fact {
        Trait::ChangesSchema => "Changes the database itself, not only its rows",
        Trait::DropsDatabase => "Deletes a whole database",
        Trait::NoFilter => "Has no filter, so it reaches every row",
        Trait::HiddenEffects => "Can do more than its text says",
        Trait::NotUnderstood => "Could not be read, so it can do anything",
    }
}

/// What a person should know before this runs, or `None` when nothing needs asking.
pub fn dangers(prepared: &Prepared) -> Option<Vec<Danger>> {
    let mut dangers: Vec<_> = prepared
        .operations
        .iter()
        .filter(|operation| operation.risk > Risk::Read)
        .map(Danger::of)
        .collect();
    if dangers.is_empty() && prepared.complete {
        return None;
    }
    let more = dangers.len().saturating_sub(DANGERS_SHOWN);
    dangers.truncate(DANGERS_SHOWN);
    if more > 0 {
        dangers.push(Danger::unnamed(format!("and {more} more")));
    }
    if !prepared.complete {
        dangers.push(Danger::unnamed("more that cannot be known before it runs"));
    }
    Some(dangers)
}

impl Console {
    /// Gives one item for a yes, and ends without one for a no.
    pub(super) fn ask(
        &mut self,
        dangers: Vec<Danger>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> mpsc::Receiver<()> {
        let name = self
            .connection(cx)
            .map(|connection| connection.face.name.clone())
            .unwrap_or_default();
        let (agree, agreed) = mpsc::channel(1);
        let dangers = Rc::new(dangers);
        let question = window.open_alert_dialog(cx, move |alert, _, cx| {
            let agree = agree.clone();
            alert
                .title(format!("Run this on {name}?"))
                .description(listed(&dangers, cx))
                .show_cancel(true)
                .ok_text("Run on production")
                .on_ok(move |_, _, _| {
                    // Full after the first yes, and closed once another run took its place.
                    agree.try_send(()).unwrap_or(());
                    true
                })
        });
        if let Some(work) = &mut self.work {
            work.wait_for_answer();
            close_when_cancelled((question, work.cancellation()), window, cx);
        }
        agreed
    }
}

/// Work that ends cancels itself, so this never waits for long after an answer.
fn close_when_cancelled(
    (question, cancel): (DialogId, CancellationToken),
    window: &Window,
    cx: &Context<Console>,
) {
    cx.spawn_in(window, async move |_, cx| {
        cancel.cancelled().await;
        // The window was closed.
        cx.update(|window, cx| window.close_dialog_by_id(question, cx))
            .unwrap_or(());
    })
    .detach();
}

fn listed(dangers: &[Danger], cx: &App) -> Div {
    let line = |danger: &Danger| {
        let reasons = danger.reasons.iter().map(|reason| {
            div()
                .text_size(px(12.))
                .text_color(cx.tokens().amber)
                .child(*reason)
        });
        div()
            .child(code_text(danger.summary.clone()))
            .children(reasons)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child("This can change or delete data for good:")
        .children(dangers.iter().map(line))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn prepared(operations: &[(&str, Risk)]) -> Prepared {
        Prepared {
            operations: operations
                .iter()
                .map(|(summary, risk)| Operation {
                    summary: (*summary).to_owned(),
                    source: String::new(),
                    risk: *risk,
                    objects: vec![],
                    traits: BTreeSet::new(),
                })
                .collect(),
            complete: true,
        }
    }

    #[test]
    fn only_a_writable_tab_on_production_asks() {
        for (access, environment, expected) in [
            (Access::ReadOnly, Environment::Development, Question::None),
            (Access::ReadOnly, Environment::Staging, Question::None),
            (Access::ReadOnly, Environment::Production, Question::None),
            (Access::Writable, Environment::Development, Question::None),
            (Access::Writable, Environment::Staging, Question::None),
            (
                Access::Writable,
                Environment::Production,
                Question::BeforeChanges,
            ),
        ] {
            assert_eq!(Question::about((access, environment)), expected);
        }
    }

    #[test]
    fn asks_about_everything_that_changes_data() {
        assert_eq!(dangers(&prepared(&[("select orders", Risk::Read)])), None);
        let mixed = prepared(&[
            ("select orders", Risk::Read),
            ("update orders", Risk::Change),
            ("drop orders", Risk::High),
        ]);
        let summaries: Vec<_> = dangers(&mixed)
            .unwrap()
            .into_iter()
            .map(|danger| danger.summary)
            .collect();
        assert_eq!(summaries, ["update orders", "drop orders"]);
        let many = prepared(&[("drop orders", Risk::High); 9]);
        assert_eq!(dangers(&many).unwrap().len(), DANGERS_SHOWN + 1);
    }

    #[test]
    fn says_why_and_stays_short() {
        let mut everything = prepared(&[(&"é".repeat(100_000), Risk::High)]);
        everything.operations[0].traits = [Trait::ChangesSchema, Trait::NoFilter].into();
        let [danger] = &dangers(&everything).unwrap()[..] else {
            panic!("there is one statement");
        };
        assert_eq!(danger.summary.chars().count(), SUMMARY_CHARACTERS);
        assert_eq!(
            danger.reasons,
            [Trait::ChangesSchema, Trait::NoFilter].map(reason)
        );
    }

    #[test]
    fn asks_when_it_cannot_know_everything_that_will_run() {
        let script = Prepared {
            complete: false,
            ..prepared(&[("select orders", Risk::Read)])
        };
        assert_eq!(dangers(&script).unwrap().len(), 1);
    }
}
