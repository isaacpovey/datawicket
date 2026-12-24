use std::ops::Range;

use datawicket_store::{ListedRun, RanBy, RanByFilter, RunOutcome};
use datawicket_ui::{
    ActiveTokens, ConnectionLabel, EmptyState, ErrorState, Tokens, code_text, title,
};
use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px, uniform_list,
};

use super::{HistoryPage, Runs};
use crate::{
    console::{count, one_line, time_since, time_taken},
    search_list::{OpenSelected, SelectNext, SelectPrevious, Step, key_context, list_row},
};

const CONNECTION_WIDTH: Pixels = px(200.);
const PERSON_WIDTH: Pixels = px(120.);
const OUTCOME_WIDTH: Pixels = px(160.);
const TIME_WIDTH: Pixels = px(90.);

impl HistoryPage {
    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.runs {
            Runs::Loading => div().into_any_element(),
            Runs::Failed(reason) => {
                ErrorState::new("History could not be read", reason.clone()).into_any_element()
            }
            Runs::Listed(runs) if runs.is_empty() => {
                let (title, message) = match self.has_filter(cx) {
                    true => ("Nothing found", "Try other words or fewer filters."),
                    false => ("Nothing yet", "Every query that runs is listed here."),
                };
                EmptyState::new(title, message).into_any_element()
            }
            Runs::Listed(runs) => {
                let rows = cx.processor(|page, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|position| Some((position, page.listed().get(position)?)))
                        .map(|row| page.row(row, cx))
                        .collect::<Vec<_>>()
                });
                uniform_list("runs", runs.len(), rows)
                    .track_scroll(&self.cursor.scroll)
                    .size_full()
                    .into_any_element()
            }
        }
    }

    fn has_filter(&self, cx: &gpui::App) -> bool {
        self.connection.is_some()
            || self.outcome.is_some()
            || self.ran_by != RanByFilter::Anyone
            || !self.search.read(cx).value().trim().is_empty()
    }

    fn row(&self, (position, run): (usize, &ListedRun), cx: &Context<Self>) -> Stateful<Div> {
        let tokens = cx.tokens();
        let known = self.services.known.read(cx).find(run.connection);
        let connection = match known {
            Some(it) => {
                ConnectionLabel::new(("connection", position), it.face.clone()).into_any_element()
            }
            None => "Deleted connection".into_any_element(),
        };
        let ran_by = match &run.ran_by {
            RanBy::You => "You".into(),
            RanBy::Agent(name) => SharedString::from(name.clone()),
            RanBy::DeletedAgent => "Deleted agent".into(),
        };
        let (outcome, color) = outcome_of(run, tokens);
        let cell = |width| div().w(width).flex_none().min_w_0().truncate();
        list_row((position, (position == self.cursor.position()).into()), cx)
            .on_click(cx.listener(move |page, _, _, cx| page.open_at(position, cx)))
            .child(
                code_text(one_line(&run.excerpt))
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                cell(CONNECTION_WIDTH)
                    .text_color(tokens.muted)
                    .child(connection),
            )
            .child(cell(PERSON_WIDTH).text_color(tokens.muted).child(ran_by))
            .child(cell(OUTCOME_WIDTH).text_color(color).child(outcome))
            .child(
                cell(TIME_WIDTH)
                    .text_color(tokens.dim)
                    .child(time_since(run.started_at)),
            )
    }
}

pub fn outcome_word(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Succeeded => "Succeeded",
        RunOutcome::Failed => "Failed",
        RunOutcome::Cancelled => "Cancelled",
        RunOutcome::Refused => "Refused",
        RunOutcome::Lost => "Connection lost",
    }
}

fn outcome_of(run: &ListedRun, tokens: &Tokens) -> (String, Hsla) {
    let word = outcome_word(run.outcome).to_owned();
    match run.outcome {
        RunOutcome::Succeeded => {
            let words = format!("{} in {}", count(run.rows, "row"), time_taken(run.took));
            (words, tokens.muted)
        }
        RunOutcome::Failed => (word, tokens.red),
        RunOutcome::Cancelled => (word, tokens.dim),
        RunOutcome::Refused | RunOutcome::Lost => (word, tokens.amber),
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = self.filters(cx);
        div()
            .size_full()
            .key_context(key_context(&self.search.read(cx).value()))
            .on_action(cx.listener(|page, _: &SelectPrevious, _, cx| {
                page.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|page, _: &SelectNext, _, cx| page.step(Step::Next, cx)))
            .on_action(cx.listener(|page, _: &OpenSelected, _, cx| {
                page.open_at(page.cursor.position(), cx);
            }))
            .px(px(28.))
            .pt(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(title("History"))
            .child(filters)
            .child(div().flex_1().min_h_0().child(self.list(cx)))
    }
}
