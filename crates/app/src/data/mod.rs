//! The rows of a table and the documents of a collection, to look at and to change.

mod ask;
mod cell_editor;
mod changes;
mod conflict;
mod editing;
mod edits;
mod filter_box;
mod keys;
mod linked;
mod looking;
mod paging;
mod panel;
mod places;
mod plan;
mod reading;
mod resolving;
mod save_bar;
mod saving;
mod sheet;
mod sort;
mod spot;
mod tab;
#[cfg(test)]
mod tests;
mod typed;
mod view;

use std::sync::Arc;

use datawicket_core::{
    browse::{Condition, Sort},
    catalog::{ObjectDetail, ObjectRef},
    engine::Returns,
};
use datawicket_runtime::ConnectionSettings;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Pixels, SharedString, Subscription, Task,
    Window,
};

use self::{
    ask::{Place, Question},
    changes::Changes,
    conflict::Conflict,
    editing::Editing,
    edits::{CannotEdit, Rows, key_fields},
    filter_box::FilterBox,
    linked::LinkedRows,
    paging::{Next, Total},
    plan::Planned,
    reading::{Reach, Reading},
    saving::{AfterSave, Saving},
    sheet::{Sheet, row_marks},
};
pub use self::{
    conflict::is_same_field,
    keys::{
        AddRow, CopyRow, DeleteRows, EditAsText, FilterByValue, LeaveOutValue, OpenLinkedRow,
        SetNull, shortcuts,
    },
    tab::{ObjectTab, TabEvent},
};
use crate::{
    console::Access,
    grid::{Direction, Marks, Sorted},
    read_route::ReadRoute,
    services::{KnownConnection, Services},
    structure::{Page, SigningIn, Trouble, highlighting},
};

type InWindow<'a, 'b> = (&'a mut Window, &'a mut Context<'b, DataView>);

pub struct DataView {
    services: Services,
    /// As it was when the rows were first asked for. What is shown came from there.
    connection: ConnectionSettings,
    whereabouts: Whereabouts,
    object: ObjectRef,
    returns: Returns,
    described: Described,
    describing: Option<Task<()>>,
    shown: Option<Shown>,
    reading: Option<Reading>,
    /// Why there is nothing newer to show.
    trouble: Option<Trouble>,
    signing_in: Option<SigningIn>,
    /// What was asked last. Differs from what is shown while that is read, or when it failed.
    wanted: Question,
    filter: FilterBox,
    access: Access,
    reads: ReadRoute,
    changes: Changes,
    editing: Option<Editing>,
    planned: Planned,
    saving: Option<Saving>,
    after_save: Option<AfterSave>,
    conflict: Option<Conflict>,
    notice: Option<Notice>,
    linked: LinkedRows,
    /// As it was last drawn.
    width: Pixels,
    focus: FocusHandle,
    /// Ends when another answer from the server is wanted for the same thing.
    asking: Option<Task<()>>,
    _changes: Vec<Subscription>,
}

/// Whether the connection still leads to where the rows came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whereabouts {
    Here,
    Moved,
}

enum Described {
    Asking,
    Known(Arc<ObjectDetail>),
    /// The rows can still be read.
    NotKnown,
}

struct Shown {
    reads: ReadRoute,
    question: Question,
    /// Of these rows when nobody sorts them.
    order_at_first: Option<Sort>,
    sheet: Sheet,
    next: Next,
    /// How many meet the filter of these rows, and the count that will say so exactly.
    total: Total,
    counting: Option<Task<()>>,
    /// The size of all rows.
    held: usize,
    _events: Subscription,
}

/// Said in the strip below the rows, until the next thing somebody does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    words: SharedString,
    offer: Offer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    Nothing,
    AllowWrites,
}

/// What a view asks the window to do.
#[derive(Debug, Clone, PartialEq)]
pub enum DataEvent {
    /// Shows the rows of another table that meet all of these.
    OpenRows(ObjectRef, Vec<Condition>),
    OpenQuery(String),
    /// Another part of the tab.
    TurnTo(Page),
}

impl EventEmitter<DataEvent> for DataView {}

impl DataView {
    pub fn new(
        (known, object, conditions): (&KnownConnection, ObjectRef, Vec<Condition>),
        services: Services,
        (window, cx): InWindow<'_, '_>,
    ) -> Self {
        let filter = FilterBox::new((known, &object), (window, cx));
        let changes = cx.observe_in(&services.known, window, |view, _, window, cx| {
            view.follow_connection((window, cx));
        });
        let grammar = highlighting(known.engine.descriptor().language);
        let mut view = Self {
            connection: services.known.read(cx).tree.settings(&known.saved),
            whereabouts: Whereabouts::Here,
            object,
            returns: known.engine.descriptor().returns,
            described: Described::NotKnown,
            describing: None,
            shown: None,
            reading: None,
            trouble: None,
            signing_in: None,
            wanted: Question::default(),
            filter,
            access: Access::for_grid(&known.saved),
            reads: ReadRoute::Automatic,
            changes: Changes::default(),
            editing: None,
            planned: Planned::new(grammar, (window, cx)),
            after_save: None,
            saving: None,
            conflict: None,
            notice: None,
            linked: LinkedRows::default(),
            width: Pixels::MAX,
            focus: cx.focus_handle().tab_stop(true),
            asking: None,
            services,
            _changes: vec![changes],
        };
        view.suggest_columns(cx);
        view.describe(cx);
        match conditions.is_empty() {
            true => view.read((Question::default(), Reach::Start), (window, cx)),
            false => view.look_for(conditions, (window, cx)),
        }
        view
    }

    fn known<'a>(&self, cx: &'a App) -> Option<&'a KnownConnection> {
        self.services.known.read(cx).find(self.connection.writer.id)
    }

    fn place(&self) -> Place {
        self.place_on(self.shown.as_ref().map_or(self.reads, |shown| shown.reads))
    }

    fn place_on(&self, reads: ReadRoute) -> Place {
        Place::new(&self.services, (&self.connection, &self.object, reads))
    }

    /// What one of them is called.
    fn thing(&self) -> &'static str {
        match self.returns {
            Returns::Rows => "row",
            Returns::Documents => "document",
        }
    }

    fn detail(&self) -> Option<&Arc<ObjectDetail>> {
        match &self.described {
            Described::Known(detail) => Some(detail),
            Described::Asking | Described::NotKnown => None,
        }
    }

    /// What is known already stays until there is an answer.
    fn describe(&mut self, cx: &mut Context<Self>) {
        let detail = self.services.bridge.run(self.place().detail());
        self.describing = Some(cx.spawn(async move |view, cx| {
            let detail = detail.await;
            // The tab may be closed by now.
            view.update(cx, |view, cx| {
                view.know(detail.ok().and_then(Result::ok), cx)
            })
            .unwrap_or(());
        }));
        if self.detail().is_none() {
            self.described = Described::Asking;
        }
    }

    fn know(&mut self, detail: Option<ObjectDetail>, cx: &mut Context<Self>) {
        match detail {
            Some(detail) => self.described = Described::Known(Arc::new(detail)),
            None if self.detail().is_none() => self.described = Described::NotKnown,
            None => {}
        }
        let is_exact = |shown: &Shown| matches!(shown.total, Total::Exactly(_));
        if self.shown.as_ref().is_some_and(|shown| !is_exact(shown)) {
            self.estimate_again();
        }
        self.mark(cx);
    }

    fn key(&self) -> Result<Vec<String>, CannotEdit> {
        key_fields(self.detail().ok_or(CannotEdit::NotDescribed)?)
    }

    /// Lets something look at where the rows are from. `None` when none of them can be changed.
    fn with_rows<T>(&self, act: impl FnOnce(&Rows<'_>) -> T, cx: &App) -> Option<T> {
        let key = self.key().ok()?;
        let shown = self.shown.as_ref()?;
        Some(act(&Rows {
            object: &self.object,
            key: &key,
            columns: shown.sheet.columns(cx),
        }))
    }

    /// Paints what is sorted, linked and changed.
    fn mark(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(shown) = &self.shown else {
            return;
        };
        let columns = shown.sheet.columns(cx).unwrap_or_default();
        let position_of = |name: &String| columns.iter().position(|it| it.name == *name);
        let sorted = shown.question.sort.as_ref().and_then(|sort| {
            Some(Sorted {
                column: position_of(sort.path.first()?)?,
                direction: match sort.descending {
                    true => Direction::Down,
                    false => Direction::Up,
                },
            })
        });
        let links = self.detail().map(|detail| linked::leading_away(detail));
        let links = links.unwrap_or_default();
        let marks = Marks {
            sorted,
            links: links.iter().filter_map(position_of).collect(),
            rows: row_marks(self.changes.now()),
        };
        shown.sheet.clone().mark(marks, cx);
    }

    /// Preserve drafts while the connection points elsewhere. A save already sent can
    /// finish in the meantime, but its refresh must wait for the original endpoints.
    fn follow_connection(&mut self, (window, cx): InWindow<'_, '_>) {
        cx.notify();
        let now = self
            .services
            .known
            .read(cx)
            .settings(self.connection.writer.id);
        if now
            .as_ref()
            .is_some_and(|settings| self.connection.is_same_place(settings))
        {
            if self.whereabouts == Whereabouts::Here || self.shown.is_none() {
                return;
            }
            self.whereabouts = Whereabouts::Here;
            self.suggest_columns(cx);
            self.trouble = None;
            if self.after_save.is_some() && !self.has_unsaved() {
                self.read_shown_again((window, cx));
            }
            return;
        }
        if now
            .as_ref()
            .is_some_and(|settings| settings.writer.read_only)
        {
            self.access = Access::ReadOnly;
        }
        self.drop_question((window, cx));
        self.whereabouts = Whereabouts::Moved;
        self.trouble = Some(match now {
            Some(_) => Trouble::connection_changed(),
            None => Trouble::connection_deleted(),
        });
        self.invalidate_rows(cx);
    }

    fn invalidate_rows(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        self.describing = None;
        if self
            .saving
            .as_ref()
            .is_some_and(|save| save.stage == saving::Stage::Comparing)
        {
            self.saving = None;
        }
        self.notice = None;
        self.conflict = None;
        self.filter
            .completion
            .update(cx, |completion, cx| completion.suggest_from(None, cx));
        if let Some(shown) = &mut self.shown {
            shown.counting = None;
        }
        self.asking = None;
        self.signing_in = None;
        self.linked.forget();
        if !self.has_unsaved() {
            self.forget_places(cx);
            self.shown = None;
            self.described = Described::NotKnown;
        }
    }

    /// Something typed, changed or on its way that would be lost.
    pub fn has_unsaved(&self) -> bool {
        !self.changes.is_empty() || self.editing.is_some() || self.saving.is_some()
    }

    fn say(&mut self, words: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            words: words.into(),
            offer: Offer::Nothing,
        });
        cx.notify();
    }
}

impl Focusable for DataView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.shown {
            Some(shown) => shown.sheet.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}
