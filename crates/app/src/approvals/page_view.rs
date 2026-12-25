use std::ops::Range;

use datawicket_runtime::{PendingApproval, QuestionId};
use datawicket_ui::{
    ActiveTokens, ConnectionFace, ConnectionLabel, EmptyState, ErrorState, Icon, Selection,
    on_press, title,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window,
    accesskit::Role, canvas, div, px, uniform_list,
};
use time::OffsetDateTime;

use super::{
    CONTEXT, ScrollBack, ScrollOn, SelectNext, SelectPrevious, agent_of,
    earlier::{Decided, mark, time_of},
    page::{ApprovalsPage, Decisions, Room, RowKey, Shown},
    request_view::with_keys,
    task_of,
    titles::capitalised,
    words::{decision_word, minutes_left, time_left},
};
use crate::{agents::about, search_list::Step};

const LIST_WIDTH: Pixels = px(320.);
const LEAST_LIST_WIDTH: Pixels = px(240.);
/// The longest of the buttons fits.
const LEAST_REQUEST_WIDTH: Pixels = px(340.);
/// Of the list above the request, for almost two questions.
const LOW_LIST_HEIGHT: Pixels = px(120.);
const EARLIER_HEIGHT: Pixels = px(30.);
/// Earlier decisions before their list scrolls.
const MOST_EARLIER: usize = 8;

impl ApprovalsPage {
    fn list(&self, cx: &mut Context<Self>) -> Div {
        let line = cx.tokens().line;
        let waiting = self.waiting(cx);
        match self.room {
            Room::ForBoth => div()
                .w(LIST_WIDTH)
                .min_w(LEAST_LIST_WIDTH)
                .h_full()
                .flex()
                .flex_col()
                .border_r_1()
                .border_color(line)
                .child(title("Approvals").px(px(20.)).pt(px(20.)).pb(px(12.)))
                .child(waiting.flex_1().min_h_0())
                .child(self.earlier(cx)),
            Room::ForOne => div()
                .flex_none()
                .w_full()
                .border_b_1()
                .border_color(line)
                .child(waiting.max_h(LOW_LIST_HEIGHT)),
        }
    }

    fn waiting(&self, cx: &Context<Self>) -> Stateful<Div> {
        let questions = self.questions.iter();
        let questions = questions.filter_map(|id| self.question_row(*id, cx));
        let questions: Vec<_> = questions.collect();
        let nothing = questions.is_empty().then(|| {
            div()
                .px(px(20.))
                .text_color(cx.tokens().muted)
                .child("Nothing is waiting for you.")
        });
        div()
            .id("waiting")
            .role(Role::ListBox)
            .aria_label("Waiting for you")
            .overflow_y_scroll()
            .children(questions)
            .children(nothing)
    }

    fn question_row(&self, id: QuestionId, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let tokens = cx.tokens();
        let question = self.question(id, cx)?;
        let is_waiting = self.services.waiting.read(cx).find(id).is_some();
        let left = (question.expires_at, OffsetDateTime::now_utc());
        let (left, left_in_words) = match is_waiting {
            true => (
                time_left(left),
                format!("Expires in {}", minutes_left(left)),
            ),
            false => ("Not waiting".to_owned(), "Not waiting".to_owned()),
        };
        let known = self.services.known.read(cx);
        let known = known.find(question.request.connection.id);
        let face = known.map(|it| &it.face);
        let task = task_of(&question, &self.services);
        let name = SharedString::from(capitalised(&task));
        let connection = face.map(|face| ConnectionLabel::new("connection", face.clone()));
        let agent = agent_of(&question);
        let place = face.map(ConnectionFace::in_words);
        let asks = asks_in_words((&question, &task));
        let words = [Some(left_in_words.into()), place, Some(asks)];
        let words = words.into_iter().flatten().collect::<Vec<SharedString>>();
        Some(
            self.row((RowKey::Question(id), key_of(&question)), cx)
                .aria_label(words.join(". "))
                .py(px(12.))
                .px(px(20.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .border_b_1()
                .border_color(tokens.line)
                .child(spread(
                    div().truncate().font_weight(FontWeight::MEDIUM).child(name),
                    div().text_color(tokens.dim).child(left),
                ))
                .child(
                    spread(
                        div().flex().overflow_hidden().children(connection),
                        div()
                            .max_w(px(120.))
                            .truncate()
                            .text_color(tokens.dim)
                            .child(agent),
                    )
                    .text_size(px(12.)),
                ),
        )
    }

    fn row(&self, (key, id): (RowKey, SharedString), cx: &Context<Self>) -> Stateful<Div> {
        let tokens = cx.tokens();
        let selection = Selection::from(self.selected(cx) == Some(key));
        let row = div()
            .id(id)
            .role(Role::ListBoxOption)
            .aria_selected(selection == Selection::Selected)
            .w_full();
        let select = cx.listener(move |page, _: &(), window, cx| page.select(key, (window, cx)));
        let row = on_press(row, select);
        match selection {
            Selection::Selected => row.bg(tokens.selected),
            Selection::Unselected => row.hover(|style| style.bg(tokens.hover)),
        }
    }

    fn earlier(&self, cx: &mut Context<Self>) -> Div {
        let content = match &self.decisions {
            Decisions::Loading => return div(),
            Decisions::Listed(decided) if decided.is_empty() => return div(),
            Decisions::Failed(reason) => div().px(px(12.)).pb(px(12.)).child(ErrorState::new(
                "Earlier decisions could not be read",
                reason.clone(),
            )),
            Decisions::Listed(decided) => {
                let rows = cx.processor(|page, range: Range<usize>, _, cx| {
                    let decided = page.decided().get(range).unwrap_or_default().iter();
                    let rows = decided.map(|decided| page.earlier_row(decided, cx));
                    rows.collect::<Vec<_>>()
                });
                let height = (0..decided.len().min(MOST_EARLIER)).map(|_| EARLIER_HEIGHT);
                div()
                    .h(height.fold(px(0.), |height, row| height + row))
                    .mb(px(8.))
                    .child(
                        uniform_list("earlier", decided.len(), rows)
                            .track_scroll(&self.scroll)
                            .size_full(),
                    )
            }
        };
        div()
            .flex_none()
            .border_t_1()
            .border_color(cx.tokens().line)
            .child(
                div()
                    .px(px(20.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_size(px(12.))
                    .text_color(cx.tokens().dim)
                    .child("Earlier today"),
            )
            .child(content)
    }

    fn earlier_row(&self, decided: &Decided, cx: &Context<Self>) -> Stateful<Div> {
        let tokens = cx.tokens();
        let approval = &decided.approval;
        let (icon, color) = mark(approval.decision, tokens);
        let id = SharedString::from(approval.id.0.to_string());
        let words = format!(
            "{}, {}: {}",
            decision_word(approval.decision),
            time_of(approval),
            decided.title
        );
        self.row((RowKey::Earlier(approval.id), id), cx)
            .aria_label(words)
            .h(EARLIER_HEIGHT)
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_color(color)
                    .child(Icon::from(icon).size(px(14.))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(tokens.muted)
                    .child(decided.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(tokens.dim)
                    .child(time_of(approval)),
            )
    }

    fn detail(&self) -> AnyElement {
        match &self.shown {
            Shown::Request(request) => request.clone().into_any_element(),
            Shown::Earlier(earlier) => earlier.clone().into_any_element(),
            Shown::Nothing if self.questions.is_empty() => EmptyState::new(
                "Nothing is waiting for you",
                "What an agent may not do on its own is asked here first.",
            )
            .into_any_element(),
            Shown::Nothing => EmptyState::new(
                "An agent is waiting for you",
                "Select what it asks for in the list.",
            )
            .into_any_element(),
        }
    }
}

/// Something at both ends of a line.
fn spread(left: Div, right: Div) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(left.flex_1().min_w_0())
        .child(right.flex_none())
}

/// What the agent chose comes last, or it could pass for something else in the same label.
fn asks_in_words((question, task): (&PendingApproval, &str)) -> SharedString {
    let caller = &question.request.caller;
    let asks = about((&caller.identity, &caller.name), |who| {
        format!("{who} wants to {task}")
    });
    asks.in_one().into()
}

/// A click only counts where it began, so each question needs a row of its own.
fn key_of(question: &PendingApproval) -> SharedString {
    question.id.to_string().into()
}

impl Room {
    fn in_width(width: Pixels) -> Self {
        match width < LEAST_LIST_WIDTH + LEAST_REQUEST_WIDTH {
            true => Self::ForOne,
            false => Self::ForBoth,
        }
    }
}

/// The sidebar and the panel take what they like, so only drawing tells how much is left.
fn look_at_width(page: WeakEntity<ApprovalsPage>) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            let room = Room::in_width(bounds.size.width);
            // What changes while a window is drawn would not be drawn again.
            cx.defer(move |cx| {
                // An error means that the page is gone.
                page.update(cx, |page, cx| page.fit(room, cx)).unwrap_or(());
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}

impl ApprovalsPage {
    fn fit(&mut self, room: Room, cx: &mut Context<Self>) {
        if self.room != room {
            self.room = room;
            cx.notify();
        }
    }
}

impl Render for ApprovalsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().relative().size_full().flex();
        let page = match self.room {
            Room::ForBoth => page,
            Room::ForOne => page.flex_col().overflow_hidden(),
        };
        let detail = div().flex_1().child(self.detail());
        let detail = match self.room {
            Room::ForBoth => detail.min_w(LEAST_REQUEST_WIDTH).h_full(),
            // Without much of its margins, so that the longest of the buttons fits.
            Room::ForOne => detail.min_h_0().mx(px(-8.)),
        };
        let page = page
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|page, _: &SelectPrevious, window, cx| {
                page.step(Step::Previous, (window, cx));
            }))
            .on_action(cx.listener(|page, _: &SelectNext, window, cx| {
                page.step(Step::Next, (window, cx));
            }))
            .child(self.list(cx))
            .child(detail)
            .child(look_at_width(cx.weak_entity()));
        match &self.shown {
            Shown::Request(request) => with_keys(page, request),
            Shown::Earlier(earlier) => {
                let (on, back) = (earlier.clone(), earlier.clone());
                page.on_action(move |_: &ScrollOn, _, cx| {
                    on.update(cx, |earlier, cx| earlier.scroll_source(Step::Next, cx));
                })
                .on_action(move |_: &ScrollBack, _, cx| {
                    back.update(cx, |earlier, cx| earlier.scroll_source(Step::Previous, cx));
                })
            }
            Shown::Nothing => page,
        }
    }
}
