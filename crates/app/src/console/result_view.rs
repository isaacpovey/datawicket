use datawicket_core::engine::Returns;
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, EmptyState, IconName, SegmentedControl, code_text,
};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, List,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, WeakEntity, div, list,
    prelude::FluentBuilder, px,
};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

use super::{
    Console, FORMATS, Page, Shown,
    export::Subject,
    results::{Ending, Results, Returned},
    words::{count, time_taken},
    work::WorkKind,
};
use crate::grid::{Layout, RowFormat, one_line};

impl Console {
    pub(super) fn result_pane(&self, cx: &mut Context<Self>) -> Div {
        let pane = div().size_full().flex().flex_col();
        let pane = pane.children(self.problem.as_ref().map(|problem| {
            div()
                .flex_none()
                .max_h(px(200.))
                .id("problem")
                .overflow_y_scroll()
                .p(px(12.))
                .child(self.error_state(problem, cx))
        }));
        let has_result = self.shown.as_ref().is_some_and(|shown| {
            shown.script.is_some() || !shown.grids.is_empty() || self.problem.is_none()
        });
        if !has_result && self.visible_work().is_none() {
            return pane.when(self.problem.is_none(), |pane| {
                pane.child(nothing_yet(self.returns(cx)))
            });
        }
        pane.child(self.result_bar(cx)).child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(div().flex_1().min_w_0().h_full().children(self.page(cx)))
                .children(self.operations(cx)),
        )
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
        if let Some(controls) = self.document_controls(cx) {
            return bar.child(controls);
        }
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
                        menu.item(export_item((format, Subject::EveryRow), console.clone()))
                    })
                }),
        )
    }

    /// Only when there is something to choose between.
    fn page_tabs(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let shown = self.shown.as_ref()?;
        let tabs = match &shown.script {
            Some(script) => shown.script_tabs(script),
            None => shown.statement_tabs(),
        };
        let tabs = tabs?.on_select(cx.listener(|console, page: &Page, _, cx| {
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
            let (verb, rows) = match (&work.kind, &self.shown) {
                (WorkKind::SignInToAws, _) => ("Signing in to AWS", None),
                (WorkKind::Export(rows), _) => ("Exporting", Some(*rows.borrow())),
                (WorkKind::Run(_), Some(shown)) if shown.finished.is_none() => {
                    ("Running", Some(shown.results.rows()))
                }
                (WorkKind::Run(_), _) => ("Running", Some(0)),
            };
            let rows = match self.returns(cx) {
                Returns::Rows => rows.map(|rows| count(rows, "row")),
                // A script says what it left only once it has ended.
                Returns::Documents => None,
            };
            return line
                .children(rows.map(|rows| div().font_weight(FontWeight::MEDIUM).child(rows)))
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
            Page::Value(_) | Page::Notices | Page::Errors => line,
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
        let line = line.children(self.origin(cx));
        line.children(warning(shown).map(|words| {
            div()
                .min_w_0()
                .truncate()
                .text_color(tokens.amber)
                .child(words)
        }))
    }

    /// Where the results came from, once the console is somewhere else.
    fn origin(&self, cx: &App) -> Option<Div> {
        let database = self.earlier_database(cx);
        let words = database.map(|earlier| format!("From {}", one_line(&earlier)));
        let words = words.or_else(|| self.earlier_schema(cx))?;
        let line = div().min_w_0().truncate();
        Some(line.text_color(cx.tokens().muted).child(words))
    }

    fn page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        match shown.page {
            Page::Notices => Some(notices(shown, cx).into_any_element()),
            Page::Value(position) => shown.value_page(position),
            Page::Errors => {
                let error = self.error_state(shown.failure.as_ref()?, cx);
                let page = div().id("errors").size_full().overflow_y_scroll();
                Some(page.p(px(12.)).child(error).into_any_element())
            }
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
    fn statement_tabs(&self) -> Option<SegmentedControl<Page>> {
        let Results {
            statements,
            notices,
            notice_count,
            ..
        } = &self.results;
        if statements.len() < 2 && notices.is_empty() {
            return None;
        }
        let tabs = SegmentedControl::new("pages", self.page);
        let tabs = (0..statements.len()).fold(tabs, |tabs, position| {
            let label = format!("Result {}", position + 1);
            tabs.segment(Page::Statement(position), label)
        });
        Some(if notices.is_empty() {
            tabs
        } else {
            tabs.segment(Page::Notices, format!("Notices {notice_count}"))
        })
    }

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

pub(super) fn export_item(
    (format, subject): (&'static dyn RowFormat, Subject),
    console: WeakEntity<Console>,
) -> PopupMenuItem {
    PopupMenuItem::new(format!("{} file…", format.name())).on_click(move |_, window, cx| {
        // The tab was closed.
        console
            .update(cx, |console, cx| {
                console.export((format, subject.clone()), (window, cx))
            })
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
            Some("Stopped at the limit. Export to get everything.")
        }
        Some(Ending::Cancelled) => Some("Cancelled"),
        Some(Ending::Failed(_)) if !shown.grids.is_empty() => Some("Incomplete"),
        Some(Ending::Finished(_) | Ending::Failed(_)) | None => shown
            .results
            .has_hidden_statements()
            .then_some("Only the first results are shown"),
    }
}

fn nothing_yet(returns: Returns) -> EmptyState {
    let hint = match returns {
        Returns::Rows => "Run a statement to see its rows here.",
        Returns::Documents => "Run the script to see what it leaves here.",
    };
    EmptyState::new("No results yet", hint)
}
