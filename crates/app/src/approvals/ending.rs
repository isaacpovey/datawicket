use std::{sync::Arc, time::Duration};

use datawicket_access::Reason;
use datawicket_core::{
    engine::{EngineError, Stop},
    operation::Operation,
};
use datawicket_runtime::{
    AgentResult, Change, ChangeEnding, Changes, DenyReason, Failure, Moment, Outcome, StoppedRun,
};
use datawicket_ui::{ActiveTokens, Tokens, Tone, code_text, read_as};
use gpui::{
    AnyElement, App, AppContext, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Stateful, StatefulInteractiveElement, Styled, Window, div, px, text,
};

use super::{titles::capitalised, words::plain};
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
const MAY_STILL_RUN: (Tone, &str) = (Tone::Warning, "It may still be running");

/// How a request ended, in place of the buttons that led to it.
pub struct Ending {
    pub words: Words,
    /// Of a script that was stopped or failed. What it changed stays.
    changes: Vec<Line>,
    sets: Vec<(String, Entity<Grid>)>,
    values: Vec<(String, Entity<Documents>)>,
    printed: Vec<Line>,
    left_out: Vec<String>,
}

/// What an agent or a database wrote comes last for a screen reader, or it could pass for what the
/// app says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    shown: String,
    read: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub title: String,
    pub detail: String,
    /// The detail for a screen reader, as with a [`Line`].
    pub read: String,
    pub tone: Tone,
}

impl Words {
    fn new((tone, title): (Tone, &str), detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            title: title.to_owned(),
            read: detail.clone(),
            detail,
            tone,
        }
    }

    fn read_as(self, read: String) -> Self {
        Self { read, ..self }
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
                stopped_as((bad("Denied"), changes)),
                format!("{} {}", denied(*reason), so_far(changes)),
            ),
            Some(Outcome::StoppedPartWay { needs, changes }) => {
                let Line { shown, read } = stopped((needs, changes));
                Self::new(stopped_as((unclear("Stopped part way"), changes)), shown).read_as(read)
            }
            Some(Outcome::Failed { error, changes }) => Self::failed((error, changes)),
            Some(Outcome::Pending { .. } | Outcome::Running { .. }) | None => Self::new(
                unclear("Not waiting any more"),
                "What came of it is not kept any longer. If it ran, it is in History.",
            ),
        }
    }

    fn failed((error, changes): (&Failure, &Changes)) -> Self {
        match error {
            Failure::Running(EngineError::StopUnconfirmed(stop)) => {
                Self::new(MAY_STILL_RUN, may_still_run((*stop, changes)))
            }
            Failure::Running(EngineError::TimedOut(limit)) => Self::new(
                (Tone::Danger, "It took too long"),
                too_long((*limit, changes)),
            ),
            Failure::Running(_)
            | Failure::Opening(_)
            | Failure::ConnectionChanged
            | Failure::TooManyOperations
            | Failure::Store(_) => {
                let error = sentence(&plain(&error.to_string()));
                let so_far = so_far(changes);
                Self::new(
                    stopped_as(((Tone::Danger, "It failed"), changes)),
                    format!("{error} {so_far}"),
                )
                .read_as(format!("{so_far} The error: {error}"))
            }
        }
    }
}

fn stopped_as((heading, changes): ((Tone, &'static str), &Changes)) -> (Tone, &'static str) {
    match changes.run {
        StoppedRun::Over => heading,
        StoppedRun::MayGoOn => MAY_STILL_RUN,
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
    match (changes.run, changes.is_empty()) {
        (StoppedRun::Over, true) => "As far as is known, it changed nothing.",
        (StoppedRun::Over, false) => "It may have changed something before that.",
        (StoppedRun::MayGoOn, true) => {
            "The server did not confirm that it stopped. As far as is known, it changed nothing."
        }
        (StoppedRun::MayGoOn, false) => {
            "The server did not confirm that it stopped, so it may still change something."
        }
    }
}

/// The server may have finished it all the same, after the limit.
fn too_long((limit, changes): (Duration, &Changes)) -> String {
    let so_far = match changes.is_empty() {
        true => so_far(changes),
        false => "It may have changed something.",
    };
    let limit = time_taken(limit);
    format!("It reached its time limit of {limit}, and it is over now. {so_far}")
}

fn may_still_run((stop, changes): (Stop, &Changes)) -> String {
    let asked = match stop {
        Stop::TimedOut(limit) => format!("It reached its time limit of {}", time_taken(limit)),
        Stop::Cancelled => "It was cancelled".to_owned(),
    };
    let so_far = match changes.is_empty() {
        true => so_far(changes),
        false => "It may still change something.",
    };
    format!("{asked}, and the server did not confirm that it stopped. {so_far}")
}

fn stopped((needs, changes): (&Operation, &Changes)) -> Line {
    let needed = plain(&needs.summary);
    if changes.run == StoppedRun::MayGoOn {
        let rest = format!("{} The agent has to ask for what is left.", so_far(changes));
        return Line {
            shown: format!("It came to “{needed}”, which needs your approval too. {rest}"),
            read: format!("It needed your approval again. {rest} It came to: {needed}"),
        };
    }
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
    let rest = "It does not go on, because starting again would repeat what it did. The agent has \
                to ask for the rest.";
    Line {
        shown: format!(
            "{so_far} and then came to “{needed}”, which needs your approval too. {rest}"
        ),
        read: format!("{so_far} and then needed your approval again. {rest} It came to: {needed}"),
    }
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

fn listed(changes: &Changes) -> Vec<Line> {
    let shown = changes.listed.iter().take(MOST_CHANGES).map(told);
    let hidden = changes.listed.len().saturating_sub(MOST_CHANGES) + changes.more;
    let hidden = u64::try_from(hidden).unwrap_or(u64::MAX);
    let more = (hidden > 0).then(|| {
        let shown = format!("and {} more", grouped(hidden));
        Line {
            read: shown.clone(),
            shown,
        }
    });
    shown.chain(more).collect()
}

fn told(change: &Change) -> Line {
    let what = plain(&change.operation.summary);
    let ending = match change.ending {
        ChangeEnding::Done { affected: None } => "done".to_owned(),
        ChangeEnding::Done {
            affected: Some(number),
        } => format!("{} changed", grouped(number)),
        ChangeEnding::MayHaveRun => "may have run".to_owned(),
    };
    Line {
        shown: format!("{what}: {ending}"),
        read: format!("{}: {what}", capitalised(&ending)),
    }
}

impl Ending {
    pub fn new(outcome: Option<&Outcome>, (window, cx): (&mut Window, &mut App)) -> Self {
        let ending = Self {
            words: Words::of(outcome),
            changes: changes_of(outcome).map(listed).unwrap_or_default(),
            sets: vec![],
            values: vec![],
            printed: vec![],
            left_out: vec![],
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
        let results = result.sets.len().saturating_sub(MOST_SETS)
            + result.values.len().saturating_sub(MOST_SETS);
        let printed = result.output.iter().chain(&result.notices);
        let printed = printed.flat_map(|text| text.lines());
        let lines = printed.clone().count().saturating_sub(MOST_LINES);
        let left_out = [(results, "more result"), (lines, "more line")]
            .into_iter()
            .filter(|(number, _)| *number > 0)
            .map(|(number, what)| {
                let number = u64::try_from(number).unwrap_or(u64::MAX);
                format!("Not shown here: {}", count(number, what))
            });
        let printed = printed.take(MOST_LINES).map(|line| {
            let shown = shortened(&visible(line), LONGEST_LINE);
            Line {
                read: format!("It printed: {shown}"),
                shown,
            }
        });
        Self {
            values: values.collect(),
            printed: printed.collect(),
            left_out: left_out.collect(),
            sets,
            ..self
        }
    }

    pub fn view(&self, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let sets = self.sets.iter().enumerate();
        let sets = sets.map(|(index, (label, grid))| {
            let label = text!(id = ("set", index), label.clone());
            boxed((label, grid.clone().into_any_element()), tokens)
        });
        let values = self.values.iter().enumerate();
        let values = values.map(|(index, (label, value))| {
            let words = read_as(
                (("value", index), format!("A value: {label}")),
                div().child(label.clone()),
            );
            boxed((words, value.clone().into_any_element()), tokens)
        });
        self.around(sets.chain(values).collect(), tokens)
    }

    /// Without the rows and values, which can have the keyboard, and that can only be in one
    /// place.
    pub(super) fn out_of_view(&self, cx: &App) -> AnyElement {
        let results = self.sets.len() + self.values.len();
        let results = u64::try_from(results).unwrap_or(u64::MAX);
        let results = (results > 0).then(|| {
            let results = count(results, "result");
            div().child(text!(format!("{results} left out here, until in view.")))
        });
        self.around(results.into_iter().collect(), cx.tokens())
    }

    fn around(&self, results: Vec<Div>, tokens: &Tokens) -> AnyElement {
        let left_out = self.left_out.iter().cloned().enumerate();
        let left_out =
            left_out.map(|(index, words)| div().child(text!(id = ("left out", index), words)));
        let has_more = !self.printed.is_empty() || !self.left_out.is_empty();
        let printed = has_more.then(|| {
            code_text(div())
                .id("printed")
                .max_h(SET_HEIGHT)
                .overflow_y_scroll()
                .children(lines(&self.printed))
                .children(left_out)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.headline(tokens))
            .children(lines(&self.changes).map(|line| line.text_color(tokens.muted)))
            .children(results)
            .children(printed)
            .into_any_element()
    }

    fn headline(&self, tokens: &Tokens) -> Div {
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
            .child(read_as(
                ("detail", self.words.read.clone()),
                div().child(self.words.detail.clone()),
            ))
    }
}

fn lines(lines: &[Line]) -> impl Iterator<Item = Stateful<Div>> {
    lines
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, line)| read_as((("line", index), line.read), div().child(line.shown)))
}

fn boxed((label, content): (impl IntoElement, AnyElement), tokens: &Tokens) -> Div {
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
    use datawicket_runtime::OperationPreview;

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
                (
                    "update orders: 1,284 changed",
                    "1,284 changed: update orders",
                ),
            ),
            (
                ChangeEnding::Done { affected: None },
                ("update orders: done", "Done: update orders"),
            ),
            (
                ChangeEnding::MayHaveRun,
                ("update orders: may have run", "May have run: update orders"),
            ),
        ] {
            let Line { shown, read } = told(&change(ending));
            assert_eq!((shown.as_str(), read.as_str()), expected);
        }
    }

    #[test]
    fn changes_that_are_not_listed_are_counted() {
        let changes = Changes {
            listed: vec![change(ChangeEnding::MayHaveRun); 12],
            more: 1_000,
            run: StoppedRun::Over,
        };
        let listed = listed(&changes);
        assert_eq!(listed.len(), 11);
        assert_eq!(listed[10].read, "and 1,002 more");
    }

    #[test]
    fn a_run_that_may_go_on_is_not_called_over() {
        let limit = Duration::from_secs(42);
        let words = |error| {
            Words::of(Some(&Outcome::Failed {
                error: Failure::Running(error),
                changes: Changes {
                    listed: vec![change(ChangeEnding::MayHaveRun)],
                    more: 0,
                    run: StoppedRun::Over,
                },
            }))
        };
        let over = words(EngineError::TimedOut(limit));
        let perhaps = words(EngineError::StopUnconfirmed(Stop::TimedOut(limit)));
        assert_eq!((over.tone, perhaps.tone), (Tone::Danger, Tone::Warning));
        assert!(perhaps.detail.contains(&time_taken(limit)));
    }

    #[test]
    fn access_that_goes_away_does_not_mean_that_the_run_is_over() {
        let changes = |run| Changes {
            listed: vec![change(ChangeEnding::MayHaveRun)],
            more: 0,
            run,
        };
        let endings: [fn(Changes) -> Outcome; 3] = [
            |changes| Outcome::Denied {
                reason: DenyReason::Paused,
                changes,
            },
            |changes| Outcome::StoppedPartWay {
                changes,
                needs: Box::new(change(ChangeEnding::MayHaveRun).operation),
            },
            |changes| Outcome::Failed {
                error: Failure::ConnectionChanged,
                changes,
            },
        ];
        for ending in endings {
            let over = Words::of(Some(&ending(changes(StoppedRun::Over))));
            let perhaps = Words::of(Some(&ending(changes(StoppedRun::MayGoOn))));
            assert_eq!(perhaps.tone, Tone::Warning);
            assert_ne!((over.title, over.detail), (perhaps.title, perhaps.detail));
        }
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
                run: StoppedRun::Over,
            };
            let needs = change(may_have_run).operation;
            assert!(stopped((&needs, &changes)).shown.starts_with(expected));
        }
    }
}
