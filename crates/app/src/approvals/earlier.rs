//! What was decided today.

use std::sync::Arc;

use datawicket_store::{Approval, ApprovalDecision, History, StoreError};
use datawicket_ui::{ActiveTokens, ConnectionLabel, Icon, IconName, KeyValueList, Tokens, title};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
    div, point, px,
};
use time::{Duration, OffsetDateTime, Time};

use super::{
    source_view::{Scrolled, SourceView},
    words::{decision_word, risk_word},
};
use crate::{
    agents::{clock, in_order, local, name_of, quoted_in_full},
    console::one_line,
    search_list::Step,
    services::Services,
};

const LONGEST_TITLE: usize = 120;

/// A decision in the list.
pub struct Decided {
    pub approval: Arc<Approval>,
    /// Made once, because the source can be long.
    pub title: SharedString,
}

/// Newest first.
pub async fn load_today(history: History) -> Result<Vec<Decided>, StoreError> {
    let today = start_of_day((OffsetDateTime::now_utc(), local));
    let approvals = history.load_approvals(today).await?.into_iter();
    let decided = approvals.map(|approval| Decided {
        title: title_of(&approval.source).into(),
        approval: Arc::new(approval),
    });
    Ok(decided.collect())
}

/// Until the decisions of today are those of yesterday.
pub fn left_of_today() -> std::time::Duration {
    let now = OffsetDateTime::now_utc();
    let noon_tomorrow = start_of_day((now, local)) + Duration::hours(36);
    let left = start_of_day((noon_tomorrow, local)) - now;
    left.try_into().unwrap_or_default()
}

/// On the clock that `local` stands for, which can be put forward or back during the day.
fn start_of_day(
    (moment, local): (OffsetDateTime, impl Fn(OffsetDateTime) -> OffsetDateTime),
) -> OffsetDateTime {
    let midnight = local(moment).replace_time(Time::MIDNIGHT);
    midnight.replace_offset(local(midnight).offset())
}

/// The store has no title, only the source.
fn title_of(source: &str) -> String {
    let line = source.trim_start().lines().next().unwrap_or_default();
    let start: String = line.chars().take(LONGEST_TITLE).collect();
    let is_cut = start.len() < line.len();
    let rest = if is_cut { "…" } else { "" };
    in_order(&one_line(&start)) + rest
}

pub fn time_of(approval: &Approval) -> String {
    clock(local(approval.decided_at))
}

/// Whether it was allowed, at a glance.
pub fn mark(decision: ApprovalDecision, tokens: &Tokens) -> (IconName, Hsla) {
    match decision {
        ApprovalDecision::Approved | ApprovalDecision::ApprovedForAnHour => {
            (IconName::Check, tokens.green)
        }
        ApprovalDecision::Rejected | ApprovalDecision::Denied => (IconName::Close, tokens.red),
        ApprovalDecision::Expired => (IconName::Clock, tokens.dim),
    }
}

/// A decision that was made. Nothing in it can be answered again.
pub struct Earlier {
    services: Services,
    pub approval: Arc<Approval>,
    source: Entity<SourceView>,
    pub(super) page: ScrollHandle,
}

impl Earlier {
    pub fn new((approval, services): (Arc<Approval>, Services), cx: &mut Context<Self>) -> Self {
        let known = services.known.read(cx).find(approval.connection);
        let language = known.map(|it| it.engine.descriptor().language);
        let source = approval.source.clone();
        Self {
            source: cx.new(|cx| SourceView::new((source, language), cx)),
            services,
            approval,
            page: ScrollHandle::new(),
        }
    }

    /// First in the source, if that is a long one.
    pub fn scroll_by(&self, step: Step, cx: &mut Context<Self>) {
        let scrolled = self.source.update(cx, |source, cx| source.scroll(step, cx));
        match scrolled {
            Scrolled::Some => return,
            Scrolled::Not => {}
        }
        let distance = self.page.bounds().size.height * 0.8;
        let offset = self.page.offset();
        let top = match step {
            Step::Previous => offset.y + distance,
            Step::Next => offset.y - distance,
        };
        let top = top.max(-self.page.max_offset().y).min(px(0.));
        self.page.set_offset(point(offset.x, top));
        cx.notify();
    }

    fn agent(&self, cx: &App) -> SharedString {
        let access = self.services.agents.read(cx).read().ok();
        let agent = access.and_then(|access| access.agent(self.approval.agent));
        match agent {
            Some(agent) => name_of((&agent.identity, &agent.name)),
            None => "An agent that is not connected any more".into(),
        }
    }

    fn connection(&self, cx: &App) -> AnyElement {
        let known = self.services.known.read(cx).find(self.approval.connection);
        match known {
            Some(known) => {
                ConnectionLabel::new("connection", known.face.clone()).into_any_element()
            }
            None => "A connection that is gone".into_any_element(),
        }
    }
}

impl Render for Earlier {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let approval = &self.approval;
        let (icon, color) = mark(approval.decision, tokens);
        let reason = match approval.reason.trim() {
            "" => "None".to_owned(),
            _ => quoted_in_full(&approval.reason),
        };
        let facts = KeyValueList::default()
            .row("Decided", time_of(approval))
            .row("Agent", self.agent(cx))
            .row("Connection", self.connection(cx))
            .row("It could", risk_word(approval.risk))
            .row("Reason it gave", reason);
        let cut = (approval.decision == ApprovalDecision::Denied).then(|| {
            div()
                .text_color(tokens.muted)
                .child("Only the start of a long source is kept when your rules deny it.")
        });
        div()
            .id("earlier")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.page)
            .px(px(24.))
            .py(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .text_size(px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(color).child(Icon::from(icon)))
                    .child(title(decision_word(approval.decision))),
            )
            .child(div().mx(px(-16.)).child(facts))
            .child(self.source.clone())
            .children(cut)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{datetime, offset};

    use super::*;

    #[test]
    fn a_day_begins_at_midnight_also_when_the_clock_was_changed() {
        // As in Berlin in 2026.
        let berlin = |moment: OffsetDateTime| {
            let summer = datetime!(2026-03-29 01:00 UTC)..datetime!(2026-10-25 01:00 UTC);
            moment.to_offset(match summer.contains(&moment) {
                true => offset!(+2),
                false => offset!(+1),
            })
        };
        for (moment, expected) in [
            (
                datetime!(2026-03-29 10:00 UTC),
                datetime!(2026-03-29 00:00 +1),
            ),
            (
                datetime!(2026-10-25 10:00 UTC),
                datetime!(2026-10-25 00:00 +2),
            ),
            (
                datetime!(2026-07-01 22:30 UTC),
                datetime!(2026-07-02 00:00 +2),
            ),
            (
                datetime!(2026-12-24 22:59 UTC),
                datetime!(2026-12-24 00:00 +1),
            ),
        ] {
            assert_eq!(start_of_day((moment, berlin)), expected);
        }
    }

    #[test]
    fn a_title_is_the_start_of_the_source() {
        let long = "a".repeat(1024 * 1024);
        for (source, expected) in [
            ("", String::new()),
            ("\n\n  select 1;\nselect 2", "select 1;".to_owned()),
            ("drop\u{202e}", "drop<U+202E>".to_owned()),
            ("select 1 < 2", "select 1 < 2".to_owned()),
            (&long, "a".repeat(120) + "…"),
        ] {
            assert_eq!(title_of(source), expected);
        }
    }
}
