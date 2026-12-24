use std::{ops::Range, sync::Arc};

use datawicket_store::{QueryName, SavedQueries, SavedQuery, SavedQueryId};
use datawicket_ui::{ActiveTokens, ConnectionLabel, EmptyState, code_text, title};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use gpui_component::{
    WindowExt,
    input::{InputEvent, InputState},
    menu::{ContextMenuExt, PopupMenuItem},
};

use super::{Reason, ask_for_name};
use crate::{
    console::{one_line, time_since},
    error::AppError,
    palette::{OpenAs, OpenFound, Target},
    search_list::{
        Cursor, Delete, OpenSelected, Rename, SelectNext, SelectPrevious, Step, key_context,
        list_row, search_box,
    },
    services::Services,
};

const NAME_WIDTH: Pixels = px(260.);
const CONNECTION_WIDTH: Pixels = px(200.);
const TIME_WIDTH: Pixels = px(90.);

pub struct SavedQueriesPage {
    services: Services,
    search: Entity<InputState>,
    /// The ones with what was typed, sorted by name.
    listed: Vec<Arc<SavedQuery>>,
    cursor: Cursor<SavedQueryId>,
    finding: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<OpenFound> for SavedQueriesPage {}

impl SavedQueriesPage {
    pub fn new(services: Services, (window, cx): (&mut Window, &mut Context<Self>)) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search saved queries"));
        let typing = cx.subscribe(&search, |page, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                page.cursor.start_over();
                page.find(cx);
            }
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let changes = cx.observe(&services.queries, |page, _, cx| page.find(cx));
        let mut page = Self {
            services,
            search,
            listed: Vec::new(),
            finding: Task::ready(()),
            cursor: Cursor::default(),
            _subscriptions: [typing, changes],
        };
        page.show(page.services.queries.read(cx).all.clone(), cx);
        page
    }

    /// Not on the UI thread, because a thousand long texts take as long as a frame.
    fn find(&mut self, cx: &mut Context<Self>) {
        let typed = self.search.read(cx).value();
        let all = self.services.queries.read(cx).all.clone();
        let found = cx.background_spawn(async move { with_words(all, &typed) });
        self.finding = cx.spawn(async move |page, cx| {
            let found = found.await;
            page.update(cx, |page, cx| page.show(found, cx))
                .unwrap_or(());
        });
    }

    fn show(&mut self, found: Vec<Arc<SavedQuery>>, cx: &mut Context<Self>) {
        self.listed = found;
        self.cursor
            .list(self.listed.iter().map(|query| query.id).collect());
        cx.notify();
    }

    fn selected(&self) -> Option<&SavedQuery> {
        self.listed.get(self.cursor.selected()?).map(Arc::as_ref)
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.cursor.step(step);
        cx.notify();
    }

    fn select(&mut self, position: usize, cx: &mut Context<Self>) {
        self.cursor.select(position);
        cx.notify();
    }

    fn open(&self, cx: &mut Context<Self>) {
        if let Some(query) = self.selected() {
            cx.emit(OpenFound {
                target: Target::SavedQuery(query.id),
                open_as: OpenAs::Usual,
            });
        }
    }

    fn rename(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.selected() else {
            return;
        };
        let (id, services) = (query.id, self.services.clone());
        let before = QueryName {
            name: query.name.clone(),
            connection: query.connection,
        };
        let rename = move |now, cx: &mut App| {
            let queries = SavedQueries::new(services.store.clone());
            let work = async move {
                let renamed = queries.rename(id, now).await;
                renamed.map_err(AppError::QueriesNotChanged)
            };
            services.change(work, cx);
        };
        let request = (before, Reason::Rename, rename);
        ask_for_name(request, &self.services, (window, cx));
    }

    fn delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(query) = self.selected() {
            ask_before_deleting((query.id, &query.name), &self.services, (window, cx));
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.services.queries.read(cx).all.is_empty() {
            return EmptyState::new("Nothing saved yet", "Press ⌘S in a query to keep it here.")
                .into_any_element();
        }
        if self.listed.is_empty() {
            return EmptyState::new("Nothing found", "Try other words.").into_any_element();
        }
        let rows = cx.processor(|page, range: Range<usize>, _, cx| {
            range
                .filter_map(|position| Some((position, page.listed.get(position)?)))
                .map(|row| page.row(row, cx))
                .collect::<Vec<_>>()
        });
        uniform_list("queries", self.listed.len(), rows)
            .track_scroll(&self.cursor.scroll)
            .size_full()
            .into_any_element()
    }

    fn row(
        &self,
        (position, query): (usize, &Arc<SavedQuery>),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tokens = cx.tokens();
        let known = self.services.known.read(cx);
        let connection = match query.connection.and_then(|id| known.find(id)) {
            Some(it) => {
                ConnectionLabel::new(("connection", position), it.face.clone()).into_any_element()
            }
            None => "Any connection".into_any_element(),
        };
        let cell = |width| div().w(width).flex_none().min_w_0().truncate();
        list_row((position, (position == self.cursor.position()).into()), cx)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |page, _, _, cx| page.select(position, cx)),
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                page.select(position, cx);
                page.open(cx);
            }))
            .child(
                cell(NAME_WIDTH)
                    .font_weight(FontWeight::MEDIUM)
                    .child(query.name.clone()),
            )
            .child(
                code_text(one_line(&start_of(&query.source)))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(tokens.muted),
            )
            .child(
                cell(CONNECTION_WIDTH)
                    .text_color(tokens.muted)
                    .child(connection),
            )
            .child(
                cell(TIME_WIDTH)
                    .text_color(tokens.dim)
                    .child(time_since(query.updated_at)),
            )
    }
}

/// As much as a row has room for.
fn start_of(source: &str) -> String {
    source.chars().take(200).collect()
}

fn with_words(mut queries: Vec<Arc<SavedQuery>>, typed: &str) -> Vec<Arc<SavedQuery>> {
    let typed = typed.to_lowercase();
    let words: Vec<_> = typed.split_whitespace().collect();
    queries.retain(|query| {
        let name = query.name.to_lowercase();
        let source = query.source.to_lowercase();
        words
            .iter()
            .all(|word| name.contains(word) || source.contains(word))
    });
    queries
}

fn ask_before_deleting(
    (id, name): (SavedQueryId, &str),
    services: &Services,
    (window, cx): (&mut Window, &mut App),
) {
    let title = SharedString::from(format!("Delete {name}?"));
    let services = services.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let services = services.clone();
        alert
            .title(div().min_w_0().truncate().child(title.clone()))
            .description("Its text is deleted. A tab it is open in keeps the text.")
            .show_cancel(true)
            .ok_text("Delete query")
            .on_ok(move |_, _, cx| {
                let queries = SavedQueries::new(services.store.clone());
                let work = async move {
                    queries
                        .delete(id)
                        .await
                        .map_err(AppError::QueriesNotChanged)
                };
                services.change(work, cx);
                true
            })
    });
}

impl Focusable for SavedQueriesPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for SavedQueriesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_rows = !self.listed.is_empty();
        let keyboard = self.focus_handle(cx);
        let list = div()
            .id("saved queries")
            .size_full()
            .child(self.list(cx))
            .context_menu(move |menu, _, _| {
                let act = |label: &'static str, action| PopupMenuItem::new(label).action(action);
                match has_rows {
                    true => menu
                        .action_context(keyboard.clone())
                        .item(act("Open", Box::new(OpenSelected)))
                        .item(act("Rename", Box::new(Rename)))
                        .separator()
                        .item(act("Delete", Box::new(Delete)).danger()),
                    false => menu,
                }
            });
        div()
            .size_full()
            .key_context(key_context(&self.search.read(cx).value()))
            .on_action(cx.listener(|page, _: &SelectPrevious, _, cx| {
                page.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|page, _: &SelectNext, _, cx| page.step(Step::Next, cx)))
            .when(has_rows, |page| {
                page.on_action(cx.listener(|page, _: &OpenSelected, _, cx| page.open(cx)))
                    .on_action(cx.listener(|page, _: &Rename, window, cx| page.rename(window, cx)))
                    .on_action(cx.listener(|page, _: &Delete, window, cx| page.delete(window, cx)))
            })
            .px(px(28.))
            .pt(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(title("Saved queries"))
            .child(
                div()
                    .flex()
                    .child(search_box((&self.search, "Search saved queries"), cx)),
            )
            .child(div().flex_1().min_h_0().child(list))
    }
}
