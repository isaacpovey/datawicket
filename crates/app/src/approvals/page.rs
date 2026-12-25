use std::sync::Arc;

use datawicket_core::connection::RequestId;
use datawicket_runtime::{PendingApproval, QuestionId};
use datawicket_store::{Area, History};
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window,
};

use super::{
    count_down,
    earlier::{Decided, Earlier, left_of_today, load_today},
    request::{Place, Request},
};
use crate::{
    console::sentence,
    error::AppError,
    search_list::Step,
    services::Services,
    store_changes::{SavedPart, follow},
};

/// Everything that waits for an answer, and what was decided today.
pub struct ApprovalsPage {
    pub(super) services: Services,
    /// The one that is shown keeps its place after it was answered.
    pub(super) questions: Vec<QuestionId>,
    pub(super) decisions: Decisions,
    pub(super) shown: Shown,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) focus: FocusHandle,
    pub(super) room: Room,
    /// While something waits.
    _clock: Option<Task<()>>,
    _loading: Task<()>,
    _midnight: Task<()>,
    _decisions: Task<()>,
    _changes: [Subscription; 2],
}

/// Whether the list fits beside what it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    ForBoth,
    /// The list goes above it.
    ForOne,
}

pub(super) enum Decisions {
    Loading,
    Listed(Vec<Decided>),
    Failed(SharedString),
}

pub(super) enum Shown {
    Nothing,
    Request(Entity<Request>),
    Earlier(Entity<Earlier>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowKey {
    Question(QuestionId),
    Earlier(RequestId),
}

impl ApprovalsPage {
    pub fn new(services: Services, (window, cx): (&mut Window, &mut Context<Self>)) -> Self {
        let changes = [
            cx.observe_in(&services.waiting, window, |page, _, window, cx| {
                page.follow((window, cx));
            }),
            // Another day can have begun while the computer slept.
            cx.observe_window_activation(window, |page, window, cx| {
                if window.is_window_active() {
                    page.load(cx);
                }
            }),
        ];
        let decisions = SavedPart {
            areas: &[Area::History],
            load: || async { Ok(()) },
            failed: AppError::HistoryNotRead,
        };
        let mut page = Self {
            _decisions: follow(
                decisions,
                |page: &mut Self, (), cx| page.load(cx),
                (&services.store, &services.bridge, cx),
            ),
            services,
            questions: Vec::new(),
            decisions: Decisions::Loading,
            shown: Shown::Nothing,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            room: Room::ForBoth,
            _clock: None,
            _loading: Task::ready(()),
            _midnight: Task::ready(()),
            _changes: changes,
        };
        page.follow((window, cx));
        if let (Shown::Nothing, Some(first)) = (&page.shown, page.questions.first()) {
            page.select(RowKey::Question(*first), (window, cx));
        }
        page.load(cx);
        page
    }

    /// A new question never takes the place of the one that is shown, nor of nothing: a key that
    /// is on its way must not meet it.
    fn follow(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let waiting = self.services.waiting.clone();
        if waiting.read(cx).is_wanted()
            && let Some(wanted) = waiting.update(cx, |waiting, _| waiting.take_wanted())
        {
            self.show(wanted, (window, cx));
        }
        let shown = match self.selected(cx) {
            Some(RowKey::Question(shown)) => Some(shown),
            Some(RowKey::Earlier(_)) | None => None,
        };
        let waiting: Vec<_> = waiting.read(cx).questions().map(|it| it.id).collect();
        self._clock = match waiting.is_empty() {
            true => None,
            false => self._clock.take().or_else(|| Some(count_down(cx))),
        };
        self.questions = rows((&self.questions, &waiting), shown);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let history = History::new(self.services.store.clone());
        let loading = self.services.bridge.run(load_today(history));
        self._loading = cx.spawn(async move |page, cx| {
            let decisions = match loading.await {
                Ok(Ok(listed)) => Decisions::Listed(listed),
                Ok(Err(error)) => Decisions::Failed(sentence(&error.to_string()).into()),
                Err(panic) => Decisions::Failed(sentence(&panic.to_string()).into()),
            };
            let shown = page.update(cx, |page, cx| {
                page.decisions = decisions;
                cx.notify();
            });
            // The page may be closed by now.
            shown.unwrap_or(());
        });
        self._midnight = cx.spawn(async move |page, cx| {
            cx.background_executor().timer(left_of_today()).await;
            page.update(cx, Self::load).unwrap_or(());
        });
    }

    /// Gives it the keyboard as well.
    pub fn come_to_front(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        self.focus.focus(window, cx);
        if let Shown::Request(request) = &self.shown {
            request.update(cx, Request::start_guard);
        }
    }

    pub(super) fn decided(&self) -> &[Decided] {
        match &self.decisions {
            Decisions::Listed(listed) => listed,
            Decisions::Loading | Decisions::Failed(_) => &[],
        }
    }

    pub(super) fn selected(&self, cx: &App) -> Option<RowKey> {
        match &self.shown {
            Shown::Nothing => None,
            Shown::Request(request) => Some(RowKey::Question(request.read(cx).id())),
            Shown::Earlier(earlier) => Some(RowKey::Earlier(earlier.read(cx).approval.id)),
        }
    }

    /// What a row says about its question, also after that was answered.
    pub(super) fn question(&self, id: QuestionId, cx: &App) -> Option<Arc<PendingApproval>> {
        let waiting = self.services.waiting.read(cx).find(id);
        waiting.cloned().or_else(|| match &self.shown {
            Shown::Request(request) if request.read(cx).id() == id => {
                Some(request.read(cx).question.clone())
            }
            Shown::Request(_) | Shown::Earlier(_) | Shown::Nothing => None,
        })
    }

    fn show(
        &mut self,
        question: Arc<PendingApproval>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if self.selected(cx) == Some(RowKey::Question(question.id)) {
            return;
        }
        let shown = (question, Place::Page, self.services.clone());
        let keyboard = self.focus.clone();
        let request = cx.new(|cx| Request::new(shown, keyboard, (window, cx)));
        self.shown = Shown::Request(request);
    }

    /// Does nothing when it is gone.
    pub(super) fn select(&mut self, row: RowKey, (window, cx): (&mut Window, &mut Context<Self>)) {
        match row {
            RowKey::Question(id) => {
                let waiting = self.services.waiting.read(cx).find(id);
                let Some(question) = waiting.cloned() else {
                    return;
                };
                self.show(question, (window, cx));
            }
            RowKey::Earlier(id) => {
                let mut decided = self.decided().iter();
                let Some(decided) = decided.find(|it| it.approval.id == id) else {
                    return;
                };
                let shown = (Arc::clone(&decided.approval), self.services.clone());
                let earlier = cx.new(|cx| Earlier::new(shown, cx));
                self.shown = Shown::Earlier(earlier);
            }
        }
        // An answered question leaves the list once another one is shown.
        self.follow((window, cx));
    }

    pub(super) fn step(&mut self, step: Step, (window, cx): (&mut Window, &mut Context<Self>)) {
        if let Shown::Request(request) = &self.shown
            && request.read(cx).is_in_note((window, cx))
        {
            return;
        }
        let questions = self.questions.iter().copied().map(RowKey::Question);
        let decided = self
            .decided()
            .iter()
            .map(|it| RowKey::Earlier(it.approval.id));
        let rows: Vec<_> = questions.chain(decided).collect();
        let Some(next) = beside((&rows, self.selected(cx)), step) else {
            return;
        };
        if let RowKey::Earlier(id) = next
            && let Some(position) = self.decided().iter().position(|it| it.approval.id == id)
        {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
        self.select(next, (window, cx));
    }
}

/// `None` at both ends.
fn beside<Row: Copy + PartialEq>(
    (rows, selected): (&[Row], Option<Row>),
    step: Step,
) -> Option<Row> {
    let position = selected.and_then(|selected| rows.iter().position(|row| *row == selected));
    let next = match (position, step) {
        (None, Step::Previous | Step::Next) => 0,
        (Some(position), Step::Previous) => position.checked_sub(1)?,
        (Some(position), Step::Next) => position + 1,
    };
    rows.get(next).copied()
}

/// What waits, and what is shown where it was before.
fn rows<Id: Copy + PartialEq>((before, waiting): (&[Id], &[Id]), shown: Option<Id>) -> Vec<Id> {
    let answered = shown.filter(|shown| !waiting.contains(shown));
    let above = answered.and_then(|answered| {
        let above = before.iter().take_while(|it| **it != answered);
        let above = above.filter(|it| waiting.contains(it)).count();
        before.contains(&answered).then_some((above, answered))
    });
    match above {
        None => waiting.to_vec(),
        Some((above, answered)) => {
            let (first, others) = waiting.split_at(above);
            [first, &[answered], others].concat()
        }
    }
}

impl Focusable for ApprovalsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answered_question_stays_where_it_was_while_it_is_shown() {
        for (before, waiting, shown, expected) in [
            (vec![1, 2, 3], vec![1, 3], Some(2), vec![1, 2, 3]),
            (vec![1, 2, 3], vec![1, 3], None, vec![1, 3]),
            (vec![1, 2, 3], vec![3, 4], Some(2), vec![2, 3, 4]),
            (vec![1, 2], vec![], Some(2), vec![2]),
            (vec![1, 2], vec![1, 2, 3], Some(2), vec![1, 2, 3]),
            (vec![], vec![1], Some(9), vec![1]),
        ] {
            assert_eq!(rows((&before, &waiting), shown), expected);
        }
    }

    #[test]
    fn keys_go_to_the_row_beside_the_one_that_is_shown() {
        let rows = [1, 2, 3];
        for (selected, step, expected) in [
            (Some(1), Step::Next, Some(2)),
            (Some(3), Step::Next, None),
            (Some(1), Step::Previous, None),
            (None, Step::Next, Some(1)),
            (Some(9), Step::Previous, Some(1)),
        ] {
            assert_eq!(beside((&rows, selected), step), expected);
        }
        assert_eq!(beside((&[], None::<u8>), Step::Next), None);
    }
}
