use std::{ops::Range, sync::Arc, time::Duration};

use datawicket_core::catalog::ObjectRef;
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EventEmitter, Pixels, Point, ScrollStrategy,
    Subscription, Task, WeakEntity, Window, px,
};
use gpui_component::input::{EditorState, InputEvent, InputHitArea};

use super::{
    Answer, Insertion, Named, Subject, Suggestion,
    card::{Card, Part},
    details::Detail,
    hinting::Hinting,
    known::{Cursor, Known},
    list::List,
    names::{CatalogChanged, Names, SampleTaken},
    sql::{NameRequest, named_at},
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
    /// What the text goes on from, when it is only a part of a statement.
    lead: String,
    names: Option<Entity<Names>>,
    /// The one that a run starts in. Empty where a connection has only one.
    pub(super) database: String,
    seen: Seen,
    list: Option<List>,
    /// Ends with the next edit, so what it finds always fits the text.
    asking: Option<Asking>,
    lacks: Option<Lacks>,
    pub(super) hinting: Hinting,
    pointed: Option<Named>,
    pointing: Option<Task<()>>,
    opening: Option<Task<()>>,
    _editor_changes: [Subscription; 2],
    _names_changes: Option<[Subscription; 3]>,
}

struct Asking {
    reason: Reason,
    cause: Cause,
    _work: Task<()>,
}

/// Why the list is made again. The later ones change more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cause {
    /// More fields are known. What the list has is still right.
    Fields,
    /// There are other names.
    Names,
    Text,
}

/// Samples that would have made the last answer better.
struct Lacks {
    reason: Reason,
    samples: Vec<ObjectRef>,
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
            lead: String::new(),
            names: None,
            database: String::new(),
            list: None,
            asking: None,
            lacks: None,
            hinting: Hinting::default(),
            pointed: None,
            pointing: None,
            opening: None,
            _editor_changes: [edits, moves],
            _names_changes: None,
        }
    }

    /// For an editor that holds the end of a statement. Nothing is suggested without its start.
    pub fn complete_after(&mut self, lead: Option<String>) {
        self.lead = lead.unwrap_or_default();
    }

    /// Without names there are only keywords, and what the text itself names.
    pub fn suggest_from(&mut self, names: Option<Entity<Names>>, cx: &mut Context<Self>) {
        self._names_changes = names.as_ref().map(|names| {
            let redraw = cx.observe(names, |_, _, cx| cx.notify());
            let ask_again = cx.subscribe(names, |completion, _, _: &CatalogChanged, cx| {
                completion.catalog_changed(cx);
            });
            let add_fields = cx.subscribe(names, |completion, _, SampleTaken(object), cx| {
                completion.sample_taken(object, cx);
            });
            [redraw, ask_again, add_fields]
        });
        self.names = names;
        // What was found so far is on the other connection.
        self.opening = None;
        self.leave(cx);
        self.close(cx);
        self.hint_anew(cx);
    }

    /// The names in the text mean something else from now on.
    pub fn set_database(&mut self, database: String, cx: &mut Context<Self>) {
        if self.database != database {
            self.database = database;
            self.close(cx);
            self.hint_anew(cx);
        }
    }

    fn catalog_changed(&mut self, cx: &mut Context<Self>) {
        // It may not be there any more.
        self.leave(cx);
        self.ask_again(Cause::Names, cx);
        self.hint_anew(cx);
    }

    fn sample_taken(&mut self, object: &ObjectRef, cx: &mut Context<Self>) {
        let lacks = self.lacks.as_ref();
        let is_lacked = lacks.is_some_and(|lacks| lacks.samples.contains(object));
        if is_lacked || self.asking.is_some() {
            self.ask_again(Cause::Fields, cx);
        }
        self.hint_soon(cx);
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        let now = seen(&self.editor, cx);
        let before = std::mem::replace(&mut self.seen, now);
        self.leave(cx);
        self.asking = None;
        self.lacks = None;
        self.hint_after_typing_at(now.cursor, cx);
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
            self.hint_about_typed(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        self.lacks = None;
        if self.list.take().is_some() {
            cx.notify();
        }
    }

    pub fn ask(&mut self, reason: Reason, cx: &mut Context<Self>) {
        self.ask_because((reason, Cause::Text), cx);
    }

    /// For the same text. Names that come after a run open no list on their own.
    fn ask_again(&mut self, cause: Cause, cx: &mut Context<Self>) {
        let asking = self.asking.as_ref();
        let asking = asking.map(|asking| (asking.reason, asking.cause.max(cause)));
        let shown = self.list.as_ref().map(|_| (Reason::Asked, cause));
        let lacks = self.lacks.as_ref().filter(|_| cause == Cause::Fields);
        let lacking = lacks.map(|lacks| (lacks.reason, cause));
        if let Some(asked) = asking.or(shown).or(lacking) {
            self.ask_because(asked, cx);
        }
    }

    fn ask_because(&mut self, (reason, cause): (Reason, Cause), cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let (text, offset) = (editor.text().clone(), editor.cursor());
        if text.len() > SEARCHED_BYTES {
            return self.close(cx);
        }
        let usage = self.names.as_ref().map(|names| &names.read(cx).usage);
        let usage = usage.map(Arc::clone).unwrap_or_default();
        let (known, database) = (self.known(cx), self.database.clone());
        let lead = self.lead.clone();
        let answer = cx.background_spawn(async move {
            let text = format!("{lead}{text}");
            let cursor = Cursor {
                text: &text,
                offset: lead.len() + offset,
                database: &database,
            };
            let mut answer = known.complete(cursor, &usage);
            if !shows(reason, &answer.suggestions, &text) {
                answer.suggestions.clear();
            }
            let found = answer.suggestions.into_iter();
            answer.suggestions = found.filter_map(|it| after_lead(it, &lead)).collect();
            answer
        });
        let work = cx.spawn(async move |completion, cx| {
            let answer = answer.await;
            // The tab was closed.
            completion
                .update(cx, |completion, cx| completion.show(answer, cx))
                .unwrap_or(());
        });
        self.asking = Some(Asking {
            reason,
            cause,
            _work: work,
        });
    }

    pub(super) fn known(&self, cx: &mut App) -> Known {
        let names = self.names.as_ref();
        let known = names.map(|names| names.update(cx, |names, cx| names.up_to_date(cx)));
        known.unwrap_or_default()
    }

    fn show(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let Some(Asking { reason, cause, .. }) = self.asking.take() else {
            return;
        };
        let Answer {
            suggestions,
            note,
            unsampled,
        } = answer;
        let before = self.list.take().filter(|_| cause != Cause::Text);
        let has_any = !suggestions.is_empty();
        self.list = has_any.then(|| List::new((suggestions, note), before));
        let samples = unsampled.clone();
        self.lacks = Some(Lacks { reason, samples });
        self.take_samples(unsampled, cx);
        self.describe_selected(cx);
        cx.notify();
    }

    pub(super) fn take_samples(&self, wanted: Vec<ObjectRef>, cx: &mut Context<Self>) {
        if let Some(names) = &self.names {
            names.update(cx, |names, cx| names.take_samples(wanted, cx));
        }
    }

    pub fn list(&self) -> Option<&List> {
        self.list.as_ref()
    }

    /// Not while the list is for the text before the last edit.
    pub fn takes_keys(&self) -> bool {
        let asking = self.asking.as_ref();
        self.list.is_some() && asking.is_none_or(|asking| asking.cause == Cause::Fields)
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
        list.describing = subject.map(|subject| {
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
        self.asking = None;
        self.lacks = None;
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
        // Names in a script have no card.
        let Known::Sql(catalog) = names.read(cx).known.clone() else {
            return Task::ready(None);
        };
        if text.len() > SEARCHED_BYTES {
            return Task::ready(None);
        }
        let lead = self.lead.clone();
        cx.background_executor().spawn(async move {
            let named = named_at(NameRequest {
                text: &format!("{lead}{text}"),
                offset: lead.len() + offset,
                catalog: &catalog,
            })?;
            let range = moved_back(&named.range, lead.len())?;
            Some(Named { range, ..named })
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
        let mut card = names.known.card(subject, known)?;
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

/// As it is in the text without its lead. `None` for what would change the lead.
fn after_lead(suggestion: Suggestion, lead: &str) -> Option<Suggestion> {
    let replaces = moved_back(&suggestion.inserts.replaces, lead.len())?;
    let inserts = Insertion {
        replaces,
        ..suggestion.inserts
    };
    Some(Suggestion {
        inserts,
        ..suggestion
    })
}

fn moved_back(range: &Range<usize>, by: usize) -> Option<Range<usize>> {
    Some(range.start.checked_sub(by)?..range.end.checked_sub(by)?)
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
