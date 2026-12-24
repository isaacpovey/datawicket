//! What was run, by you and by agents.

mod filters;
#[cfg(test)]
mod tests;
mod view;

use datawicket_core::connection::ConnectionId;
use datawicket_store::{Area, History, HistoryFilter, ListedRun, RanByFilter, RunOutcome};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};

use crate::{
    console::sentence,
    error::AppError,
    palette::{OpenAs, OpenFound, Target},
    search_list::{Cursor, Step},
    services::Services,
    store_changes::{SavedPart, follow},
};

pub struct HistoryPage {
    services: Services,
    search: Entity<InputState>,
    connection: Option<ConnectionId>,
    ran_by: RanByFilter,
    outcome: Option<RunOutcome>,
    runs: Runs,
    cursor: Cursor,
    loading: Task<()>,
    _new_runs: Task<()>,
    _typing: Subscription,
}

enum Runs {
    Loading,
    Listed(Vec<ListedRun>),
    Failed(SharedString),
}

impl EventEmitter<OpenFound> for HistoryPage {}

impl HistoryPage {
    pub fn new(services: Services, (window, cx): (&mut Window, &mut Context<Self>)) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search history"));
        let typing = cx.subscribe(&search, |page, _, event: &InputEvent, cx| match event {
            InputEvent::Change => page.show_from_the_top(cx),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let new_runs = SavedPart {
            area: Area::History,
            load: || async { Ok(()) },
            failed: AppError::HistoryNotRead,
        };
        let mut page = Self {
            _new_runs: follow(
                new_runs,
                |page: &mut Self, (), cx| page.load(cx),
                (&services.store, &services.bridge, cx),
            ),
            _typing: typing,
            services,
            search,
            connection: None,
            ran_by: RanByFilter::Anyone,
            outcome: None,
            runs: Runs::Loading,
            cursor: Cursor::default(),
            loading: Task::ready(()),
        };
        page.load(cx);
        page
    }

    fn filter(&self, cx: &App) -> HistoryFilter {
        let words = self.search.read(cx).value();
        HistoryFilter {
            words: words.split_whitespace().map(str::to_owned).collect(),
            connection: self.connection,
            ran_by: self.ran_by,
            outcome: self.outcome,
        }
    }

    /// What is listed now stays until the answer is there.
    fn load(&mut self, cx: &mut Context<Self>) {
        let history = History::new(self.services.store.clone());
        let filter = self.filter(cx);
        let listing = self
            .services
            .bridge
            .run(async move { history.list(filter).await });
        self.loading = cx.spawn(async move |page, cx| {
            let runs = match listing.await {
                Ok(Ok(runs)) => Runs::Listed(runs),
                Ok(Err(error)) => Runs::Failed(sentence(&error.to_string()).into()),
                Err(panic) => Runs::Failed(sentence(&panic.to_string()).into()),
            };
            page.update(cx, |page, cx| page.show(runs, cx))
                .unwrap_or(());
        });
    }

    fn show(&mut self, runs: Runs, cx: &mut Context<Self>) {
        self.runs = runs;
        self.cursor.position = self
            .cursor
            .position
            .min(self.listed().len().saturating_sub(1));
        cx.notify();
    }

    fn show_from_the_top(&mut self, cx: &mut Context<Self>) {
        self.cursor.select(0, self.listed().len());
        self.load(cx);
        cx.notify();
    }

    fn listed(&self) -> &[ListedRun] {
        match &self.runs {
            Runs::Listed(runs) => runs,
            Runs::Loading | Runs::Failed(_) => &[],
        }
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.cursor.step(step, self.listed().len());
        cx.notify();
    }

    fn open_at(&mut self, position: usize, cx: &mut Context<Self>) {
        self.cursor.select(position, self.listed().len());
        if let Some(run) = self.listed().get(self.cursor.position) {
            cx.emit(OpenFound {
                target: Target::Run(run.id),
                open_as: OpenAs::Usual,
            });
        }
        cx.notify();
    }
}

impl Focusable for HistoryPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}
