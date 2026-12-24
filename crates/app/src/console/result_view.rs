use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, EmptyState, ErrorState, IconName, SegmentedControl, code_text,
};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, List,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, WeakEntity, div, list,
    prelude::FluentBuilder, px,
};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

use super::{
    Console, FORMATS, Page, Shown,
    results::{Ending, Returned},
    words::{count, time_taken},
    work::WorkKind,
};
use crate::grid::{Layout, RowFormat};

impl Console {
    pub(super) fn result_pane(&self, cx: &mut Context<Self>) -> Div {
        let pane = div().size_full().flex().flex_col();
        let pane = pane.children(self.problem.clone().map(|problem| {
            div()
                .flex_none()
                .max_h(px(200.))
                .id("problem")
                .overflow_y_scroll()
                .p(px(12.))
                .child(ErrorState::new(problem.title, problem.message).severity(problem.severity))
        }));
        let has_result = self
            .shown
            .as_ref()
            .is_some_and(|shown| !shown.grids.is_empty() || self.problem.is_none());
        if !has_result && self.visible_work().is_none() {
            return pane.when(self.problem.is_none(), |pane| pane.child(nothing_yet()));
        }
        pane.child(self.result_bar(cx))
            .child(div().flex_1().min_h_0().children(self.page(cx)))
    }

    fn result_bar(&self, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let bar = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .border_b_1()
            .border_color(tokens.line)
            .children(self.page_tabs(cx))
            .child(self.summary(cx).flex_1().min_w_0());
        if self.grid().is_none() {
            return bar;
        }
        let console = cx.weak_entity();
        bar.child(
            SegmentedControl::new("layout", self.layout)
                .segment(Layout::Table, "Table")
                .segment(Layout::Json, "JSON")
                .on_select(cx.listener(|console, layout: &Layout, _, cx| {
                    console.show_as(*layout, cx);
                })),
        )
        .child(
            Button::new("Export")
                .icon(IconName::ArrowUpRight)
                .kind(ButtonKind::Quiet)
                .dropdown_menu(move |menu, _, _| {
                    let formats = FORMATS.iter().copied();
                    formats.fold(menu, |menu, format| {
                        menu.item(export_item(format, console.clone()))
                    })
                }),
        )
    }

    /// Only when there is something to choose between.
    fn page_tabs(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Shown { results, page, .. } = self.shown.as_ref()?;
        let statements = results.statements.len();
        if statements < 2 && results.notices.is_empty() {
            return None;
        }
        let tabs = (0..statements).fold(SegmentedControl::new("pages", *page), |tabs, position| {
            let label = format!("Result {}", position + 1);
            tabs.segment(Page::Statement(position), label)
        });
        let tabs = if results.notices.is_empty() {
            tabs
        } else {
            tabs.segment(Page::Notices, format!("Notices {}", results.notice_count))
        };
        let tabs = tabs.on_select(cx.listener(|console, page: &Page, _, cx| {
            console.show_page(*page, cx);
        }));
        Some(
            div()
                .id("page-tabs")
                .max_w(px(480.))
                .min_w_0()
                .overflow_x_scroll()
                .child(tabs),
        )
    }

    fn summary(&self, cx: &App) -> Div {
        let tokens = cx.tokens();
        let line = div().flex().items_center().gap(px(8.)).truncate();
        if let Some((work, time)) = self.visible_work() {
            let rows = match (&work.kind, &self.shown) {
                (WorkKind::Export(rows), _) => *rows.borrow(),
                (WorkKind::Run(_), Some(shown)) if shown.finished.is_none() => shown.results.rows(),
                (WorkKind::Run(_), _) => 0,
            };
            let verb = match work.kind {
                WorkKind::Run(_) => "Running",
                WorkKind::Export(_) => "Exporting",
            };
            return line
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(count(rows, "row")),
                )
                .child(
                    div()
                        .text_color(tokens.muted)
                        .child(format!("{verb} for {}", time_taken(time))),
                );
        }
        let Some(shown) = &self.shown else {
            return line;
        };
        let line = match shown.page {
            Page::Notices => line,
            Page::Statement(position) => {
                let statement = shown.results.statements.get(position);
                let took = statement.and_then(|statement| statement.took);
                line.children(statement.map(|statement| {
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(returned_words(statement.returned))
                }))
                .children(took.map(|took| div().text_color(tokens.muted).child(time_taken(took))))
            }
        };
        line.children(warning(shown).map(|words| {
            div()
                .min_w_0()
                .truncate()
                .text_color(tokens.amber)
                .child(words)
        }))
    }

    fn page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        match shown.page {
            Page::Notices => Some(notices(shown, cx).into_any_element()),
            Page::Statement(position) => match shown.grids.get(position).cloned().flatten() {
                Some(grid) => Some(grid.into_any_element()),
                None => {
                    let returned = shown.results.statements.get(position)?.returned;
                    let is_done = shown.results.statements[position].took.is_some();
                    is_done.then(|| {
                        EmptyState::new(returned_words(returned), "The statement returned no rows.")
                            .into_any_element()
                    })
                }
            },
        }
    }
}

impl Shown {
    /// One line more than there are notices when some are not kept.
    pub(super) fn list_new_notices(&self) {
        let listed = self.notices.item_count();
        let lines = self.results.notices.len() + self.results.hidden_notices().min(1);
        if lines > listed {
            self.notices.splice(listed..listed, lines - listed);
        }
    }

    fn notice(&self, position: usize, cx: &App) -> Div {
        let line = match self.results.notices.get(position) {
            Some(notice) => code_text(notice.clone()).line_height(px(20.)),
            None => div()
                .text_color(cx.tokens().dim)
                .child(format!("and {} more", self.results.hidden_notices())),
        };
        line.pb(px(6.))
    }
}

/// Builds only the notices on screen, because the server decides how many and how long they are.
fn notices(shown: &Shown, cx: &Context<Console>) -> List {
    let notice = cx.processor(|console, position, _, cx| {
        let shown = console.shown.as_ref();
        div()
            .children(shown.map(|shown| shown.notice(position, cx)))
            .into_any_element()
    });
    list(shown.notices.clone(), notice).size_full().p(px(16.))
}

fn export_item(format: &'static dyn RowFormat, console: WeakEntity<Console>) -> PopupMenuItem {
    PopupMenuItem::new(format!("{} file…", format.name())).on_click(move |_, window, cx| {
        // The tab was closed.
        console
            .update(cx, |console, cx| console.export(format, (window, cx)))
            .unwrap_or(());
    })
}

fn returned_words(returned: Returned) -> String {
    match returned {
        Returned::Nothing => "Done".to_owned(),
        Returned::Changed(rows) => format!("{} changed", count(rows, "row")),
        Returned::Rows(rows) => count(rows, "row"),
    }
}

/// Said beside the numbers, because without it they would mislead.
fn warning(shown: &Shown) -> Option<&'static str> {
    match &shown.results.ending {
        Some(Ending::Finished(summary)) if summary.truncated => {
            Some("Stopped at the limit. Export to get every row.")
        }
        Some(Ending::Cancelled) => Some("Cancelled"),
        Some(Ending::Failed(_)) if !shown.grids.is_empty() => Some("Incomplete"),
        Some(Ending::Finished(_) | Ending::Failed(_)) | None => shown
            .results
            .has_hidden_statements()
            .then_some("Only the first results are shown"),
    }
}

fn nothing_yet() -> EmptyState {
    EmptyState::new("No results yet", "Run a statement to see its rows here.")
}
