use std::sync::Arc;

use datawicket_access::Reason;
use datawicket_core::operation::Operation;
use datawicket_runtime::{AgentResult, Change, ChangeEnding, Changes, DenyReason, Moment, Outcome};
use datawicket_ui::{ActiveTokens, Tokens, Tone, code_text};
use gpui::{
    AnyElement, App, AppContext, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, StatefulInteractiveElement, Styled, Text, Window, div, px, text,
};

use super::words::plain;
use crate::{
    agents::{quoted_in_full, shortened, visible},
    console::{count, grouped, sentence, time_taken},
    grid::{Csv, Grid, GridSetup, Json, Layout, Nested, TabSeparated},
    playground::{Documents, Layout as DocumentsAs},
    tree::Shared,
};

const MOST_SETS: usize = 5;
const MOST_CHANGES: usize = 10;
const MOST_LINES: usize = 100;
const LONGEST_LINE: usize = 400;
const SET_HEIGHT: Pixels = px(220.);

/// How a request ended, in place of the buttons that led to it.
pub struct Ending {
    pub words: Words,
    /// Of a script that was stopped or failed. What it changed stays.
    changes: Vec<String>,
    sets: Vec<(String, Entity<Grid>)>,
    values: Vec<(String, Entity<Documents>)>,
    lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub title: String,
    pub detail: String,
    pub tone: Tone,
}

impl Words {
    fn new((tone, title): (Tone, &str), detail: impl Into<String>) -> Self {
        Self {
            title: title.to_owned(),
            detail: detail.into(),
            tone,
        }
    }

    /// `None` when the result was asked for too late.
    pub fn of(outcome: Option<&Outcome>) -> Self {
        let bad = |title| (Tone::Danger, title);
        let unclear = |title| (Tone::Warning, title);
        match outcome {
            Some(Outcome::Done(result)) => Self::new(
                (Tone::Success, "Done"),
                format!("It ran in {}.{}", time_taken(result.took), cut(result)),
            ),
            Some(Outcome::Rejected { note: None, asked }) => {
                Self::new((Tone::Neutral, "Rejected"), never_approved(*asked))
            }
            Some(Outcome::Rejected {
                note: Some(note),
                asked,
            }) => Self::new(
                (Tone::Neutral, "Rejected"),
                format!(
                    "{} The agent was told: {}",
                    never_approved(*asked),
                    quoted_in_full(note)
                ),
            ),
            Some(Outcome::Expired { asked }) => Self::new(
                unclear("Not answered in time"),
                format!("{} The agent can ask again.", never_approved(*asked)),
            ),
            Some(Outcome::Denied { reason, changes }) => Self::new(
                bad("Denied"),
                format!("{} {}", denied(*reason), so_far(changes)),
            ),
            Some(Outcome::StoppedPartWay { needs, changes }) => {
                Self::new(unclear("Stopped part way"), stopped((needs, changes)))
            }
            Some(Outcome::Failed { error, changes }) => {
                let error = sentence(&plain(&error.to_string()));
                Self::new(bad("It failed"), format!("{error} {}", so_far(changes)))
            }
            Some(Outcome::Pending { .. } | Outcome::Running { .. }) | None => Self::new(
                unclear("Not waiting any more"),
                "What came of it is not kept any longer. If it ran, it is in History.",
            ),
        }
    }
}

fn never_approved(asked: Moment) -> &'static str {
    match asked {
        Moment::BeforeItRan => "It did not run.",
        Moment::WhileItRan { .. } => {
            "It did not go on. Reads that came before this question may have run already."
        }
    }
}

fn cut(result: &AgentResult) -> &'static str {
    match result.truncated {
        true => " Some of the result was left out because it is too large. The agent got the same.",
        false => "",
    }
}

fn denied(reason: DenyReason) -> &'static str {
    match reason {
        DenyReason::Rule(Reason::ConnectionHidden) => "The agent cannot see this connection.",
        DenyReason::Rule(
            Reason::DropsDatabase | Reason::TemporaryGrant | Reason::ConnectionLevel(_),
        ) => "What you allow agents to do rules it out.",
        DenyReason::Paused => "All agents were paused.",
        DenyReason::AgentBlocked => "The agent is blocked.",
        DenyReason::AgentRemoved => "The agent was removed.",
    }
}

fn so_far(changes: &Changes) -> &'static str {
    match changes.is_empty() {
        true => "As far as is known, it changed nothing.",
        false => "It may have changed something before that.",
    }
}

fn stopped((needs, changes): (&Operation, &Changes)) -> String {
    let endings = || changes.listed.iter().map(|change| change.ending);
    let did_change = |ending| {
        matches!(
            ending,
            ChangeEnding::Done {
                affected: Some(1..)
            }
        )
    };
    let may_have_run = |ending| ending == ChangeEnding::MayHaveRun;
    let so_far = if endings().any(did_change) {
        "It changed something"
    } else if endings().any(may_have_run) {
        "It may have changed something"
    } else {
        "It ran something that can change data"
    };
    format!(
        "{so_far} and then came to “{}”, which needs your approval too. It does not go on, \
         because starting again would repeat what it did. The agent has to ask for the rest.",
        plain(&needs.summary)
    )
}

fn changes_of(outcome: Option<&Outcome>) -> Option<&Changes> {
    match outcome? {
        Outcome::Done(result) => Some(&result.changes),
        Outcome::Denied { changes, .. }
        | Outcome::StoppedPartWay { changes, .. }
        | Outcome::Failed { changes, .. } => Some(changes),
        Outcome::Pending { .. }
        | Outcome::Running { .. }
        | Outcome::Rejected { .. }
        | Outcome::Expired { .. } => None,
    }
}

fn listed(changes: &Changes) -> Vec<String> {
    let shown = changes.listed.iter().take(MOST_CHANGES).map(told);
    let hidden = changes.listed.len().saturating_sub(MOST_CHANGES) + changes.more;
    let hidden = u64::try_from(hidden).unwrap_or(u64::MAX);
    let more = (hidden > 0).then(|| format!("and {} more", grouped(hidden)));
    shown.chain(more).collect()
}

fn told(change: &Change) -> String {
    let what = plain(&change.operation.summary);
    match change.ending {
        ChangeEnding::Done { affected: None } => format!("{what}: done"),
        ChangeEnding::Done {
            affected: Some(number),
        } => format!("{what}: {} changed", grouped(number)),
        ChangeEnding::MayHaveRun => format!("{what}: may have run"),
    }
}

impl Ending {
    pub fn new(outcome: Option<&Outcome>, (window, cx): (&mut Window, &mut App)) -> Self {
        let ending = Self {
            words: Words::of(outcome),
            changes: changes_of(outcome).map(listed).unwrap_or_default(),
            sets: vec![],
            values: vec![],
            lines: vec![],
        };
        let Some(Outcome::Done(result)) = outcome else {
            return ending;
        };
        ending.with_result(result, (window, cx))
    }

    fn with_result(self, result: &AgentResult, (window, cx): (&mut Window, &mut App)) -> Self {
        let sets = result.sets.iter().take(MOST_SETS).map(|set| {
            let rows = u64::try_from(set.rows.len()).unwrap_or(u64::MAX);
            let setup = GridSetup {
                columns: set.columns.clone(),
                formats: &[&TabSeparated, &Csv, &Json],
                layout: Layout::Table,
                nested: Nested::Written,
            };
            let grid = cx.new(|cx| Grid::new(setup, window, cx));
            grid.update(cx, |grid, cx| grid.push(set.rows.clone(), cx));
            (count(rows, "row"), grid)
        });
        let sets = sets.collect();
        let values = result.values.iter().take(MOST_SETS).map(|named| {
            let value = Shared::new(Arc::new(named.value.clone()), cx);
            let documents = cx.new(|cx| Documents::new((value, DocumentsAs::Tree), cx));
            (plain(&named.label), documents)
        });
        let hidden = result.sets.len().saturating_sub(MOST_SETS)
            + result.values.len().saturating_sub(MOST_SETS);
        let hidden = (hidden > 0).then(|| format!("{hidden} more results are not shown here."));
        let printed = result.output.iter().chain(&result.notices);
        let printed = printed.flat_map(|text| text.lines()).take(MOST_LINES);
        let printed = printed.map(|line| shortened(&visible(line), LONGEST_LINE));
        Self {
            values: values.collect(),
            lines: printed.chain(hidden).collect(),
            sets,
            ..self
        }
    }

    pub fn view(&self, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let sets = self.sets.iter().enumerate().map(|(index, (label, grid))| {
            let label = text!(id = ("set", index), label.clone());
            boxed((label, grid.clone().into_any_element()), tokens)
        });
        let values = self
            .values
            .iter()
            .enumerate()
            .map(|(index, (label, value))| {
                let label = text!(id = ("value", index), label.clone());
                boxed((label, value.clone().into_any_element()), tokens)
            });
        let printed = (!self.lines.is_empty()).then(|| {
            code_text(div())
                .id("printed")
                .max_h(SET_HEIGHT)
                .overflow_y_scroll()
                .children(
                    self.lines
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(index, line)| div().child(text!(id = ("line", index), line))),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.headline(tokens))
            .children(
                self.changes
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, change)| {
                        let change = text!(id = ("change", index), change);
                        div().text_color(tokens.muted).child(change)
                    }),
            )
            .children(sets)
            .children(values)
            .children(printed)
            .into_any_element()
    }

    pub(super) fn headline(&self, tokens: &Tokens) -> Div {
        let (color, background) = self.words.tone.colors(tokens);
        div()
            .p(px(14.))
            .rounded(px(9.))
            .bg(background)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(text!(self.words.title.clone())),
            )
            .child(div().child(text!(self.words.detail.clone())))
    }
}

fn boxed((label, content): (Text, AnyElement), tokens: &Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_color(tokens.muted).child(label))
        .child(
            div()
                .h(SET_HEIGHT)
                .w_full()
                .overflow_hidden()
                .rounded(px(9.))
                .border_1()
                .border_color(tokens.line)
                .child(content),
        )
}

#[cfg(test)]
mod tests {
    use datawicket_runtime::{Failure, OperationPreview};

    use super::{super::titles::tests::asked, *};

    fn change(ending: ChangeEnding) -> Change {
        Change {
            operation: asked("update orders", OperationPreview::NotCounted).operation,
            ending,
        }
    }

    #[test]
    fn a_change_that_may_have_run_is_not_called_done() {
        for (ending, expected) in [
            (
                ChangeEnding::Done {
                    affected: Some(1_284),
                },
                "update orders: 1,284 changed",
            ),
            (ChangeEnding::Done { affected: None }, "update orders: done"),
            (ChangeEnding::MayHaveRun, "update orders: may have run"),
        ] {
            assert_eq!(told(&change(ending)), expected);
        }
    }

    #[test]
    fn changes_that_are_not_listed_are_counted() {
        let changes = Changes {
            listed: vec![change(ChangeEnding::MayHaveRun); 12],
            more: 1_000,
        };
        let listed = listed(&changes);
        assert_eq!(listed.len(), 11);
        assert_eq!(listed[10], "and 1,002 more");
    }

    #[test]
    fn only_a_run_that_worked_looks_like_one() {
        let failed = Outcome::Failed {
            error: Failure::ConnectionChanged,
            changes: Changes::default(),
        };
        let asked = Moment::BeforeItRan;
        for (outcome, tone) in [
            (Some(Outcome::Done(Arc::default())), Tone::Success),
            (Some(Outcome::Rejected { note: None, asked }), Tone::Neutral),
            (Some(Outcome::Expired { asked }), Tone::Warning),
            (Some(failed), Tone::Danger),
            (None, Tone::Warning),
        ] {
            let words = Words::of(outcome.as_ref());
            assert_eq!(words.tone, tone);
        }
    }

    #[test]
    fn reads_that_may_have_run_are_not_denied() {
        let while_it_ran = Moment::WhileItRan { needed: 0 };
        for (asked, start) in [
            (Moment::BeforeItRan, "It did not run."),
            (while_it_ran, "It did not go on. Reads "),
        ] {
            for outcome in [
                Outcome::Rejected { note: None, asked },
                Outcome::Expired { asked },
            ] {
                assert!(Words::of(Some(&outcome)).detail.starts_with(start));
            }
        }
    }

    #[test]
    fn a_change_is_only_certain_when_one_was_done() {
        let done = |affected| ChangeEnding::Done { affected };
        let may_have_run = ChangeEnding::MayHaveRun;
        for (endings, expected) in [
            (vec![may_have_run], "It may have changed something "),
            (vec![may_have_run, done(Some(1))], "It changed something "),
            (
                vec![done(Some(0)), may_have_run],
                "It may have changed something ",
            ),
            (vec![done(Some(0))], "It ran something "),
            (vec![done(None)], "It ran something "),
        ] {
            let changes = Changes {
                listed: endings.into_iter().map(change).collect(),
                more: 0,
            };
            let needs = change(may_have_run).operation;
            assert!(stopped((&needs, &changes)).starts_with(expected));
        }
    }
}
