use std::{ops::Range, rc::Rc, sync::Arc, time::Duration};

use datawicket_core::{catalog::ObjectRef, engine::Language};
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EventEmitter, Pixels, Point, ScrollStrategy,
    Subscription, Task, UniformListScrollHandle, WeakEntity, Window, px,
};
use gpui_component::input::{EditorState, InputEvent, InputHitArea};

use super::{
    Insertion, Named, Subject, Suggestion,
    card::{Card, Part},
    details::Detail,
    names::{CatalogChanged, Names},
    sql::{CompleteRequest, NameRequest, card, complete, named_at},
    typing::{Edit, Reason, Seen, edit, shows},
};
use crate::{console::SEARCHED_BYTES, search_list::Step};

/// How long the pointer rests on a name before its card shows.
const POINTER_RESTS: Duration = Duration::from_millis(400);
/// Moving through the list should not ask the server about everything in it.
const SELECTION_RESTS: Duration = Duration::from_millis(150);
/// How far from a character still counts as pointing at it.
const NEAR: Pixels = px(8.);

/// The suggestions in one editor, and what it says about the name under the pointer.
pub struct Completion {
    pub(super) editor: Entity<EditorState>,
    language: Language,
    names: Option<Entity<Names>>,
    seen: Seen,
    list: Option<List>,
    /// Ends with the next edit, so what it finds always fits the text.
    asking: Option<Asking>,
    pointed: Option<Named>,
    pointing: Option<Task<()>>,
    opening: Option<Task<()>>,
    _editor_changes: [Subscription; 2],
    _names_changes: Option<[Subscription; 2]>,
}

struct Asking {
    reason: Reason,
    _work: Task<()>,
}

pub struct List {
    pub found: Rc<[Suggestion]>,
    pub selected: usize,
    pub scroll: UniformListScrollHandle,
    _describe: Option<Task<()>>,
}

/// Somebody clicked on its name.
pub struct OpenTable(pub ObjectRef);

impl EventEmitter<OpenTable> for Completion {}

impl Completion {
    pub fn new(editor: Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        let edits = cx.subscribe(
            &editor,
            |completion, _, event: &InputEvent, cx| match event {
                InputEvent::Change => completion.text_changed(cx),
                InputEvent::Blur => completion.close(cx),
                InputEvent::PressEnter { .. } | InputEvent::Focus => {}
            },
        );
        let moves = cx.observe(&editor, |completion, _, cx| completion.cursor_moved(cx));
        Self {
            seen: seen(&editor, cx),
            editor,
            language: Language::Sql,
            names: None,
            list: None,
            asking: None,
            pointed: None,
            pointing: None,
            opening: None,
            _editor_changes: [edits, moves],
            _names_changes: None,
        }
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    /// Without names there are only keywords, and what the text itself names.
    pub fn suggest_from(&mut self, names: Option<Entity<Names>>, cx: &mut Context<Self>) {
        self._names_changes = names.as_ref().map(|names| {
            let redraw = cx.observe(names, |_, _, cx| cx.notify());
            let ask_again = cx.subscribe(names, |completion, _, _: &CatalogChanged, cx| {
                completion.catalog_changed(cx);
            });
            [redraw, ask_again]
        });
        self.names = names;
        // What was found so far is on the other connection.
        self.opening = None;
        self.leave(cx);
        self.close(cx);
    }

    fn catalog_changed(&mut self, cx: &mut Context<Self>) {
        // It may not be there any more.
        self.leave(cx);
        let asked = self.asking.as_ref().map(|asking| asking.reason);
        let shown = self.list.as_ref().map(|_| Reason::Asked);
        if let Some(reason) = asked.or(shown) {
            self.ask(reason, cx);
        }
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        let now = seen(&self.editor, cx);
        let before = std::mem::replace(&mut self.seen, now);
        self.leave(cx);
        self.asking = None;
        let editor = self.editor.read(cx);
        if now == before || editor.is_composing() {
            return self.close(cx);
        }
        let last = editor.text().chars_at(now.cursor).reversed().next();
        match edit(before, now, last) {
            Edit::Typed(last) => self.ask(Reason::Typed(last), cx),
            Edit::Erased if self.list.is_some() => self.ask(Reason::Stays, cx),
            Edit::Erased | Edit::Other => self.close(cx),
        }
    }

    fn cursor_moved(&mut self, cx: &mut Context<Self>) {
        let now = seen(&self.editor, cx);
        // Edits are for `text_changed`.
        if now.length == self.seen.length && now.cursor != self.seen.cursor {
            self.seen = now;
            self.close(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        if self.list.take().is_some() {
            cx.notify();
        }
    }

    pub fn ask(&mut self, reason: Reason, cx: &mut Context<Self>) {
        match self.language {
            Language::Sql => {}
            // Its suggestions are ticket 19.
            Language::JavaScript => return self.close(cx),
        }
        let editor = self.editor.read(cx);
        let (text, cursor) = (editor.text().clone(), editor.cursor());
        if text.len() > SEARCHED_BYTES {
            return self.close(cx);
        }
        let (catalog, usage) = match &self.names {
            Some(names) => {
                let names = names.read(cx);
                (Arc::clone(&names.catalog), Arc::clone(&names.usage))
            }
            None => Default::default(),
        };
        let found = cx.background_spawn(async move {
            let text = text.to_string();
            let found = complete(CompleteRequest {
                text: &text,
                cursor,
                catalog: &catalog,
                usage: &usage,
            });
            shows(reason, &found, &text).then_some(found)
        });
        let work = cx.spawn(async move |completion, cx| {
            let found = found.await;
            // The tab was closed.
            completion
                .update(cx, |completion, cx| completion.show(found, cx))
                .unwrap_or(());
        });
        self.asking = Some(Asking {
            reason,
            _work: work,
        });
    }

    fn show(&mut self, found: Option<Vec<Suggestion>>, cx: &mut Context<Self>) {
        self.asking = None;
        self.list = found.map(|found| List {
            found: found.into(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _describe: None,
        });
        self.describe_selected(cx);
        cx.notify();
    }

    pub fn list(&self) -> Option<&List> {
        self.list.as_ref()
    }

    /// Not while the list is for the text before the last edit.
    pub fn takes_keys(&self) -> bool {
        self.list.is_some() && self.asking.is_none()
    }

    pub fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(list) = &mut self.list else {
            return;
        };
        let count = list.found.len();
        list.selected = match step {
            Step::Next => (list.selected + 1) % count,
            Step::Previous => (list.selected + count - 1) % count,
        };
        list.scroll
            .scroll_to_item(list.selected, ScrollStrategy::Nearest);
        self.describe_selected(cx);
        cx.notify();
    }

    fn describe_selected(&mut self, cx: &mut Context<Self>) {
        let Some(list) = &mut self.list else {
            return;
        };
        let selected = list.found.get(list.selected);
        let subject = selected.and_then(|selected| selected.subject.clone());
        list._describe = subject.map(|subject| {
            cx.spawn(async move |completion, cx| {
                cx.background_executor().timer(SELECTION_RESTS).await;
                // The tab was closed.
                completion
                    .update(cx, |completion, cx| completion.describe(&subject, cx))
                    .unwrap_or(());
            })
        });
    }

    fn describe(&self, subject: &Subject, cx: &mut Context<Self>) {
        if let Some(table) = subject.table()
            && let Some(names) = &self.names
        {
            names.update(cx, |names, cx| names.load_detail(table, cx));
        }
    }

    pub fn accept_selected(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let selected = self.list.as_ref().map(|list| list.selected);
        if let Some(selected) = selected {
            self.accept(selected, (window, cx));
        }
    }

    pub fn accept(&mut self, position: usize, (window, cx): (&mut Window, &mut Context<Self>)) {
        if !self.takes_keys() {
            return;
        }
        let list = self.list.take();
        let accepted = list.and_then(|list| list.found.get(position).cloned());
        let Some(Suggestion { inserts, .. }) = accepted else {
            return;
        };
        self.editor.update(cx, |editor, cx| {
            let Insertion {
                replaces,
                text,
                cursor,
            } = inserts;
            let cursor = replaces.start + cursor;
            editor.set_selected_range(replaces, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(cursor..cursor, cx);
        });
        self.seen = seen(&self.editor, cx);
        cx.notify();
    }

    /// Shows what the name under the pointer stands for, once it rests there.
    pub fn point_at(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let under = self.offset_under(pointer, cx);
        let is_shown = |offset: usize| {
            let pointed = self.pointed.as_ref();
            pointed.is_some_and(|pointed| holds(&pointed.range, offset))
        };
        if under.is_some_and(is_shown) {
            return;
        }
        self.leave(cx);
        self.pointing = under.map(|offset| {
            cx.spawn(async move |completion, cx| {
                // The tab was closed.
                rest_at(offset, &completion, cx).await.unwrap_or(());
            })
        });
    }

    fn show_card(&mut self, named: Option<Named>, cx: &mut Context<Self>) {
        if let Some(named) = &named {
            self.describe(&named.subject, cx);
        }
        self.pointed = named;
        cx.notify();
    }

    /// The pointer is somewhere else.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.pointing = None;
        if self.pointed.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_table_at(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(offset) = self.offset_under(pointer, cx) else {
            return;
        };
        let named = self.find_name(offset, cx);
        self.opening = Some(cx.spawn(async move |completion, cx| {
            let named = named.await;
            let table = named.as_ref().and_then(|named| named.subject.table());
            let Some(table) = table.cloned() else {
                return;
            };
            // The tab was closed.
            completion
                .update(cx, |_, cx| cx.emit(OpenTable(table)))
                .unwrap_or(());
        }));
    }

    fn offset_under(&self, pointer: Point<Pixels>, cx: &App) -> Option<usize> {
        let editor = self.editor.read(cx);
        let InputHitArea::Text { offset, .. } = editor.hit_test(pointer)?.area else {
            return None;
        };
        // Beside the end of a line, the nearest character can be far away.
        let near = editor.range_to_bounds(&(offset..offset))?.dilate(NEAR);
        near.contains(&pointer).then_some(offset)
    }

    fn find_name(&self, offset: usize, cx: &App) -> Task<Option<Named>> {
        let text = self.editor.read(cx).text().clone();
        let Some(names) = &self.names else {
            return Task::ready(None);
        };
        if text.len() > SEARCHED_BYTES {
            return Task::ready(None);
        }
        let catalog = Arc::clone(&names.read(cx).catalog);
        cx.background_executor().spawn(async move {
            named_at(NameRequest {
                text: &text.to_string(),
                offset,
                catalog: &catalog,
            })
        })
    }

    /// The name that has a card without the list.
    pub fn pointed(&self) -> Option<&Named> {
        self.pointed.as_ref().filter(|_| self.list.is_none())
    }

    pub fn card(&self, subject: &Subject, cx: &App) -> Option<Card> {
        let names = self.names.as_ref()?.read(cx);
        let detail = subject.table().and_then(|table| names.detail(table));
        let known = match detail {
            Some(Detail::Known(detail)) => Some(detail),
            Some(Detail::Loading { .. } | Detail::Failed) | None => None,
        };
        let mut card = card(subject, (&names.catalog, known))?;
        if matches!(detail, Some(Detail::Failed)) {
            card.parts
                .push(Part::words("Its indexes could not be loaded."));
        }
        Some(card)
    }
}

async fn rest_at(
    offset: usize,
    completion: &WeakEntity<Completion>,
    cx: &mut AsyncApp,
) -> gpui::Result<()> {
    cx.background_executor().timer(POINTER_RESTS).await;
    let named = completion.update(cx, |it, cx| it.find_name(offset, cx))?;
    let named = named.await;
    completion.update(cx, |completion, cx| completion.show_card(named, cx))
}

fn holds(range: &Range<usize>, offset: usize) -> bool {
    (range.start..=range.end).contains(&offset)
}

fn seen(editor: &Entity<EditorState>, cx: &App) -> Seen {
    let editor = editor.read(cx);
    Seen {
        length: editor.text().len(),
        cursor: editor.cursor(),
    }
}
