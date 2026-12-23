use std::rc::Rc;

use datawicket_core::{connection::Environment, engine::Prepared, operation::Risk};
use datawicket_ui::code_text;
use gpui::{Context, Div, ParentElement, Styled, Window, div, px};
use gpui_component::WindowExt;
use tokio::sync::mpsc;

use super::{Console, access::Access};

const SUMMARIES_SHOWN: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The gate refuses changes anyway, or this is not production.
    None,
    BeforeHighRisk,
}

impl Question {
    pub fn about((access, environment): (Access, Environment)) -> Self {
        match (access, environment) {
            (Access::Writable, Environment::Production) => Self::BeforeHighRisk,
            (Access::ReadOnly, _) | (_, Environment::Staging | Environment::Development) => {
                Self::None
            }
        }
    }
}

/// What a person should know before this runs, or `None` when nothing needs asking.
pub fn dangers(prepared: &Prepared) -> Option<Vec<String>> {
    let high: Vec<_> = prepared
        .operations
        .iter()
        .filter(|operation| operation.risk == Risk::High)
        .map(|operation| operation.summary.clone())
        .collect();
    if high.is_empty() && prepared.complete {
        return None;
    }
    let more = high.len().saturating_sub(SUMMARIES_SHOWN);
    let hidden = (more > 0).then(|| format!("and {more} more"));
    let unknown = (!prepared.complete).then(|| "more that cannot be known before it runs".into());
    Some(
        high.into_iter()
            .take(SUMMARIES_SHOWN)
            .chain(hidden)
            .chain(unknown)
            .collect(),
    )
}

impl Console {
    /// Gives one item for a yes, and ends without one for a no.
    pub(super) fn ask(
        &mut self,
        dangers: Vec<String>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> mpsc::Receiver<()> {
        let name = self
            .connection(cx)
            .map(|connection| connection.face.name.clone())
            .unwrap_or_default();
        if let Some(work) = &mut self.work {
            work.wait_for_answer();
        }
        let (agree, agreed) = mpsc::channel(1);
        let dangers = Rc::new(dangers);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let agree = agree.clone();
            alert
                .title(format!("Run this on {name}?"))
                .description(listed(&dangers))
                .show_cancel(true)
                .ok_text("Run on production")
                .on_ok(move |_, _, _| {
                    // Full after the first yes, and closed once another run took its place.
                    agree.try_send(()).unwrap_or(());
                    true
                })
        });
        agreed
    }
}

fn listed(dangers: &[String]) -> Div {
    let lines = dangers.iter().map(|danger| code_text(danger.clone()));
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child("This can change or delete data for good:")
        .children(lines)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::operation::Operation;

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
                Question::BeforeHighRisk,
            ),
        ] {
            assert_eq!(Question::about((access, environment)), expected);
        }
    }

    #[test]
    fn asks_about_every_high_risk_statement_and_no_other() {
        let safe = prepared(&[
            ("select orders", Risk::Read),
            ("update orders", Risk::Change),
        ]);
        assert_eq!(dangers(&safe), None);
        let mixed = prepared(&[("select orders", Risk::Read), ("drop orders", Risk::High)]);
        assert_eq!(dangers(&mixed).unwrap(), ["drop orders"]);
        let many = prepared(&[("drop orders", Risk::High); 9]);
        assert_eq!(dangers(&many).unwrap().len(), SUMMARIES_SHOWN + 1);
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
