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
use crate::grid::one_line;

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

/// What a person should know before something runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dangers {
    extent: Extent,
    /// Why a script is more than an everyday change.
    reasons: Vec<&'static str>,
    changes: Vec<Danger>,
    /// Of the changes that are not listed.
    hidden: usize,
    /// Where the tab looks first for names without a schema.
    schema: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
    /// Exactly these changes.
    Listed,
    /// Whatever the script comes to.
    UntilItRuns,
}

/// Something that is about to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Danger {
    summary: String,
    /// Why it is more than an everyday change.
    reasons: Vec<&'static str>,
}

#[cfg(test)]
impl Dangers {
    pub fn changes(self) -> Vec<Danger> {
        self.changes
    }
}

impl Danger {
    fn of(operation: &Operation) -> Self {
        Self {
            // It can name every table there is.
            summary: operation.summary.chars().take(SUMMARY_CHARACTERS).collect(),
            reasons: operation.traits.iter().copied().map(danger_of).collect(),
        }
    }

    #[cfg(test)]
    pub fn new(summary: &str, facts: &[Trait]) -> Self {
        Self {
            summary: summary.to_owned(),
            reasons: facts.iter().copied().map(danger_of).collect(),
        }
    }
}

pub fn danger_of(fact: Trait) -> &'static str {
    match fact {
        Trait::ChangesSchema => "Changes the database itself, not only its rows",
        Trait::DropsDatabase => "Deletes a whole database",
        Trait::NoFilter => "Has no filter, so it reaches every row",
        Trait::HiddenEffects => "Can do more than its text says",
        Trait::NotUnderstood => "Could not be read, so it can do anything",
    }
}

/// `None` when nothing needs asking.
pub fn dangers(prepared: &Prepared) -> Option<Dangers> {
    let (extent, script, named) = match prepared.operations.as_slice() {
        operations if prepared.complete => (Extent::Listed, None, operations),
        [script, named @ ..] => (Extent::UntilItRuns, Some(script), named),
        [] => (Extent::UntilItRuns, None, [].as_slice()),
    };
    let changes = named.iter().filter(|it| it.risk > Risk::Read);
    let count = changes.clone().count();
    if count == 0 && extent == Extent::Listed {
        return None;
    }
    let reasons = script.into_iter().flat_map(|script| &script.traits);
    Some(Dangers {
        extent,
        reasons: reasons.copied().map(danger_of).collect(),
        changes: changes.take(DANGERS_SHOWN).map(Danger::of).collect(),
        hidden: count.saturating_sub(DANGERS_SHOWN),
        schema: prepared.schema.clone(),
    })
}

impl Console {
    /// Names the server and the chosen database or schema. An earlier `set search_path` may have
    /// led the tab away from the schema, and then it is not named.
    pub(super) fn question(&self, dangers: &Dangers, cx: &App) -> String {
        let name = self.connection(cx).map(|it| it.face.name.as_ref());
        let name = name.unwrap_or_default();
        let schema = self
            .schema(cx)
            .filter(|_| dangers.schema == self.schema(cx));
        match self.database(cx).or(schema) {
            Some(place) => format!("Run this in {} on {name}?", one_line(&place)),
            None => format!("Run this on {name}?"),
        }
    }

    /// Gives one item for a yes, and ends without one for a no.
    pub(super) fn ask(
        &mut self,
        dangers: Dangers,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> mpsc::Receiver<()> {
        let title = self.question(&dangers, cx);
        let (agree, agreed) = mpsc::channel(1);
        let dangers = Rc::new(dangers);
        let question = window.open_alert_dialog(cx, move |alert, _, cx| {
            let agree = agree.clone();
            alert
                .title(title.clone())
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

fn listed(dangers: &Dangers, cx: &App) -> Div {
    let reason = |reason: &&'static str| {
        div()
            .text_size(px(12.))
            .text_color(cx.tokens().amber)
            .child(*reason)
    };
    let line = |danger: &Danger| {
        div()
            .child(code_text(danger.summary.clone()))
            .children(danger.reasons.iter().map(reason))
    };
    let has_changes = !dangers.changes.is_empty();
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(match dangers.extent {
            Extent::Listed => "This can change or delete data for good:",
            Extent::UntilItRuns => {
                "This script can change data. What it changes is only known when it runs."
            }
        })
        .children(dangers.reasons.iter().map(reason))
        .children((has_changes && dangers.extent == Extent::UntilItRuns).then_some("It names:"))
        .children(dangers.changes.iter().map(line))
        .children((dangers.hidden > 0).then(|| format!("and {} more", dangers.hidden)))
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
            schema: None,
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
            .changes
            .into_iter()
            .map(|danger| danger.summary)
            .collect();
        assert_eq!(summaries, ["update orders", "drop orders"]);
        let many = prepared(&[("drop orders", Risk::High); 9]);
        let many = dangers(&many).unwrap();
        assert_eq!((many.changes.len(), many.hidden), (DANGERS_SHOWN, 4));
    }

    #[test]
    fn says_why_and_stays_short() {
        let mut everything = prepared(&[(&"é".repeat(100_000), Risk::High)]);
        everything.operations[0].traits = [Trait::ChangesSchema, Trait::NoFilter].into();
        let [danger] = &dangers(&everything).unwrap().changes[..] else {
            panic!("there is one statement");
        };
        assert_eq!(danger.summary.chars().count(), SUMMARY_CHARACTERS);
        assert_eq!(
            danger.reasons,
            [Trait::ChangesSchema, Trait::NoFilter].map(danger_of)
        );
    }

    #[test]
    fn a_script_is_asked_about_with_the_changes_that_it_names() {
        let reads = Prepared {
            complete: false,
            ..prepared(&[("script", Risk::Read)])
        };
        assert_eq!(dangers(&reads).unwrap().changes, []);
        let mut writes = Prepared {
            complete: false,
            ..prepared(&[("script", Risk::High), ("updateOne carts", Risk::Change)])
        };
        writes.operations[0].traits = [Trait::NotUnderstood].into();
        let asked = dangers(&writes).unwrap();
        assert_eq!(asked.changes, [Danger::new("updateOne carts", &[])]);
        assert_eq!(asked.reasons, [danger_of(Trait::NotUnderstood)]);
        assert_eq!(asked.extent, Extent::UntilItRuns);
    }
}
