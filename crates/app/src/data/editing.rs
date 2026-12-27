//! Changes rows on screen. Nothing is sent until somebody saves.

use datawicket_core::{engine::Returns, value::Value};
use gpui::{AppContext, Context, Entity, Focusable, Subscription};

use super::{
    DataView, InWindow, Notice, Offer, Whereabouts,
    cell_editor::{CellEditor, EditorEvent, Typed},
    changes::{Edited, RowId},
    edits::DOCUMENT_ID,
    saving::{Saving, Stage},
    spot::{Spot, names, room_after, value_in, with_value},
    typed::Kind,
};
use crate::{
    console::Access,
    grid::{Row, is_no_value, no_value},
};

/// Laying out more would hold up the window.
const MOST_TYPED: usize = 256 * 1024;

const BEING_READ: &str = "The rows are being read. Try again in a moment.";
const NOTHING_HERE: &str = "There is nothing here to change.";
const NO_NEW_ID: &str = "The _id of a document never changes. Copy the document instead.";

pub struct Editing {
    /// The row whose value it is, wherever that stands.
    row: RowId,
    path: Vec<usize>,
    pub editor: Entity<CellEditor>,
    _events: [Subscription; 2],
}

/// Why nothing can be changed now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obstacle(Notice);

impl Obstacle {
    fn of(words: impl Into<gpui::SharedString>) -> Self {
        Self(Notice {
            words: words.into(),
            offer: Offer::Nothing,
        })
    }
}

impl DataView {
    pub(super) fn locked(&self) -> bool {
        self.whereabouts == Whereabouts::Moved || self.connection.writer.read_only
    }

    pub(super) fn can_edit(&self) -> Result<(), Obstacle> {
        if self.whereabouts == Whereabouts::Moved {
            return Err(Obstacle::of("The connection leads somewhere else now."));
        }
        if self.connection.writer.read_only {
            return Err(Obstacle::of("This connection is read only."));
        }
        if self.saving.is_some() {
            return Err(Obstacle::of("The changes are being saved."));
        }
        if self.is_reading_others() {
            return Err(Obstacle::of(BEING_READ));
        }
        if self.shown.is_none() {
            return Err(Obstacle::of("There are no rows here yet."));
        }
        if let Err(reason) = self.key() {
            return Err(Obstacle::of(reason.to_string()));
        }
        match self.access {
            Access::Writable => Ok(()),
            Access::ReadOnly => Err(Obstacle(Notice {
                words: "This tab is read only.".into(),
                offer: Offer::AllowWrites,
            })),
        }
    }

    /// The answer takes the place of the rows on screen.
    fn is_reading_others(&self) -> bool {
        let reading = self.reading.as_ref();
        reading.is_some_and(super::Reading::brings_other_rows)
    }

    /// Whether something can be changed at all. Says why when it cannot. What is being typed
    /// comes first.
    pub(super) fn may_edit(&mut self, (window, cx): InWindow<'_, '_>) -> bool {
        self.notice = None;
        if !self.finish_typing((window, cx)) {
            return false;
        }
        match self.can_edit() {
            Ok(()) => true,
            Err(Obstacle(notice)) => {
                self.notice = Some(notice);
                cx.notify();
                false
            }
        }
    }

    fn row_at(&self, position: usize, cx: &gpui::App) -> Option<(RowId, Row)> {
        let row = self.shown.as_ref()?.sheet.row(position, cx)?;
        Some((self.changes.now().id_at(position), row))
    }

    /// Why this one value has to stay as it is.
    fn obstacle_at(&self, (id, row, spot): (RowId, &[Value], &Spot)) -> Option<&'static str> {
        if self.changes.now().saved.contains(&id) {
            return Some("This row is saved already. Refresh to change it again.");
        }
        if self.changes.now().is_deleted(id) {
            return Some("This row will be deleted. Undo that to change it.");
        }
        let is_id = self.returns == Returns::Documents && {
            let below = spot.path.get(1..).unwrap_or_default();
            let names = row.first().map(|document| names(document, below));
            names.is_some_and(|names| names.first().is_some_and(|name| name == DOCUMENT_ID))
        };
        (is_id && matches!(id, RowId::Loaded(_))).then_some(NO_NEW_ID)
    }

    /// The value that an editor would open with, or why there cannot be one.
    fn value_to_edit<'a>(
        &self,
        spot: &Spot,
        cx: &'a gpui::App,
    ) -> Result<(RowId, &'a Value), &'static str> {
        let sheet = self.shown.as_ref().map(|shown| &shown.sheet);
        let row = sheet.and_then(|sheet| sheet.values(spot.row, cx));
        let row = row.ok_or(NOTHING_HERE)?;
        let id = self.changes.now().id_at(spot.row);
        if let Some(words) = self.obstacle_at((id, row, spot)) {
            return Err(words);
        }
        let value = value_in(row, &spot.path).ok_or(NOTHING_HERE)?;
        let fits = room_after(value, MOST_TYPED).is_some();
        fits.then_some((id, value))
            .ok_or("This is too long to change here.")
    }

    /// Whether Return would open an editor.
    pub(super) fn can_edit_selected(&self, cx: &gpui::App) -> bool {
        let selected = self.shown.as_ref().and_then(|it| it.sheet.selected(cx));
        self.can_edit().is_ok()
            && selected.is_some_and(|spot| self.value_to_edit(&spot, cx).is_ok())
    }

    pub(super) fn edit_selected(&mut self, (window, cx): InWindow<'_, '_>) {
        let spot = self.shown.as_ref().and_then(|it| it.sheet.selected(cx));
        if let Some(spot) = spot
            && self.may_edit((window, cx))
        {
            self.edit((spot, None), (window, cx));
        }
    }

    /// The whole document, or the part of it that is selected.
    pub(super) fn edit_as_text(&mut self, (window, cx): InWindow<'_, '_>) {
        let spot = self.shown.as_ref().and_then(|it| it.sheet.selected(cx));
        if let Some(spot) = spot
            && self.may_edit((window, cx))
        {
            self.edit((spot, Some(Kind::Shell)), (window, cx));
        }
    }

    fn edit(&mut self, (spot, kind): (Spot, Option<Kind>), (window, cx): InWindow<'_, '_>) {
        let (id, value) = match self.value_to_edit(&spot, cx) {
            Ok(found) => found,
            Err(words) => return self.say(words, cx),
        };
        let kind = kind.unwrap_or_else(|| self.kind_at((&spot, value), cx));
        let typed = match Typed::of(kind, value) {
            Ok(typed) => typed,
            Err(error) => return self.say(error.to_string(), cx),
        };
        let editor = cx.new(|cx| CellEditor::new(typed, (window, cx)));
        let events = cx.subscribe_in(&editor, window, |view, _, event, window, cx| {
            view.finish_editing(event.clone(), (window, cx));
        });
        let Some(sheet) = self.shown.as_ref().map(|shown| shown.sheet.clone()) else {
            return;
        };
        sheet.edit_in(Some((&spot, editor.clone().into())), cx);
        let left = cx.on_focus(&sheet.focus_handle(cx), window, |view, window, cx| {
            view.finish_or_go_on((window, cx));
        });
        editor.focus_handle(cx).focus(window, cx);
        self.editing = Some(Editing {
            row: id,
            path: spot.path,
            editor,
            _events: [events, left],
        });
        cx.notify();
    }

    /// By the value that is there, or else by another one in the same column.
    fn kind_at(&self, (spot, value): (&Spot, &Value), cx: &gpui::App) -> Kind {
        let sheet = self.shown.as_ref().map(|shown| &shown.sheet);
        let columns = sheet.and_then(|sheet| sheet.columns(cx));
        let Some((columns, sheet)) = columns.zip(sheet) else {
            return Kind::in_document(value);
        };
        let Some(position) = spot.path.first().copied() else {
            return Kind::Text;
        };
        let name = columns.get(position).map(|column| &column.name);
        let fields = self.detail().map(|detail| detail.fields.as_slice());
        let mut fields = fields.unwrap_or_default().iter();
        let field = fields.find(|field| field.path.first() == name);
        if let Some(field) = field.filter(|field| !field.allowed_values.is_empty()) {
            return Kind::Choice(field.allowed_values.clone());
        }
        let given = |value: &Value| (!is_no_value(value)).then(|| Kind::of(value)).flatten();
        let others = (0..sheet.len(cx)).filter_map(|row| sheet.values(row, cx));
        let mut others = others.filter_map(|row| given(row.get(position)?));
        // The server reads text as whatever type the column has.
        given(value).or_else(|| others.next()).unwrap_or(Kind::Text)
    }

    /// `false` when the row cannot have this value, which the editor then says.
    fn finish_editing(&mut self, event: EditorEvent, (window, cx): InWindow<'_, '_>) -> bool {
        let Some(editing) = &self.editing else {
            return true;
        };
        let changed = match event {
            EditorEvent::Done(value) => self.with_typed((editing, value), cx),
            EditorEvent::Unchanged => Ok(None),
        };
        match changed {
            Ok(changed) => {
                self.stop_editing((window, cx));
                if let Some(changed) = changed {
                    self.change(|changes| changes.set(vec![changed]), (window, cx));
                }
                true
            }
            Err(words) => {
                let editor = editing.editor.clone();
                editor.update(cx, |editor, cx| editor.refuse(words.into(), cx));
                false
            }
        }
    }

    /// The row before and after. `None` when it is gone.
    fn with_typed(
        &self,
        (editing, value): (&Editing, Value),
        cx: &gpui::App,
    ) -> Result<Option<(RowId, Row, Row)>, &'static str> {
        let position = self.changes.now().position_of(editing.row);
        let Some((id, row)) = self.row_at(position, cx) else {
            return Ok(None);
        };
        if self.is_document(&editing.path) && !matches!(value, Value::Document(_)) {
            return Err("A document is written as { field: value }.");
        }
        let after = with_value(&row, &editing.path, value);
        match self.changes_id((id, &row, &after)) {
            true => Err(NO_NEW_ID),
            false => Ok(Some((id, row, after))),
        }
    }

    /// After a click elsewhere.
    fn finish_or_go_on(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.finish_typing((window, cx))
            && let Some(editing) = &self.editing
        {
            editing.editor.focus_handle(cx).focus(window, cx);
        }
    }

    pub(super) fn stop_editing(&mut self, (window, cx): InWindow<'_, '_>) -> Option<Editing> {
        let editing = self.editing.take()?;
        cx.notify();
        if let Some(shown) = &self.shown {
            let sheet = shown.sheet.clone();
            sheet.edit_in(None, cx);
            sheet.focus_handle(cx).focus(window, cx);
        }
        Some(editing)
    }

    fn is_document(&self, path: &[usize]) -> bool {
        self.returns == Returns::Documents && path.len() == 1
    }

    fn changes_id(&self, (id, before, after): (RowId, &Row, &Row)) -> bool {
        let id_of = |row: &Row| match row.first() {
            Some(Value::Document(fields)) => {
                let field = fields.iter().find(|(name, _)| name == DOCUMENT_ID);
                field.map(|(_, value)| value.clone())
            }
            _ => None,
        };
        matches!(id, RowId::Loaded(_))
            && self.returns == Returns::Documents
            && match (id_of(before), id_of(after)) {
                (Some(before), Some(after)) => !super::changes::is_same(&before, &after),
                (None, None) => false,
                (Some(_), None) | (None, Some(_)) => true,
            }
    }

    /// Shows what changed, and what would be sent for it.
    pub(super) fn change(
        &mut self,
        change: impl FnOnce(&mut super::Changes),
        (window, cx): InWindow<'_, '_>,
    ) {
        let before = self.changes.now().clone();
        change(&mut self.changes);
        let now = &self.changes.now().touched;
        // What was compared is no longer what would be saved.
        self.conflict.take_if(|conflict| {
            before.touched.get(&conflict.position) != now.get(&conflict.position)
        });
        self.follow_changes(&before, cx);
        self.plan((window, cx));
    }

    pub(super) fn follow_changes(&mut self, before: &Edited, cx: &mut Context<Self>) {
        if let Some(shown) = &self.shown {
            let sheet = shown.sheet.clone();
            sheet.follow((before, self.changes.now()), cx);
        }
        self.mark(cx);
    }

    pub(super) fn set_null(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.may_edit((window, cx)) {
            return;
        }
        let mut problem = None;
        let mut rows: Vec<(RowId, Row, Row)> = Vec::new();
        for spot in self.selection(cx) {
            let Some((id, row)) = self.row_at(spot.row, cx) else {
                continue;
            };
            let obstacle = match self.is_document(&spot.path) {
                true => Some("Select a field to set it to null."),
                false => self.obstacle_at((id, &row, &spot)),
            };
            match rows.last_mut().filter(|(last, ..)| *last == id) {
                _ if obstacle.is_some() => problem = obstacle,
                Some((.., after)) => *after = with_value(after, &spot.path, Value::Null),
                None => {
                    let after = with_value(&row, &spot.path, Value::Null);
                    rows.push((id, row, after));
                }
            }
        }
        self.change(|changes| changes.set(rows), (window, cx));
        if let Some(words) = problem {
            self.say(words, cx);
        }
    }

    fn selection(&self, cx: &gpui::App) -> Vec<Spot> {
        let sheet = self.shown.as_ref().map(|shown| &shown.sheet);
        sheet.map(|sheet| sheet.selection(cx)).unwrap_or_default()
    }

    /// Whatever the new row leaves out is filled in by the server.
    pub(super) fn add_row(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.may_edit((window, cx)) {
            return;
        }
        let columns = self.shown.as_ref().and_then(|it| it.sheet.columns(cx));
        let is_document = columns.is_none();
        let row: Row = match columns {
            Some(columns) => columns.iter().map(|_| no_value()).collect(),
            None => [Value::Document(Vec::new())].into(),
        };
        self.change(|changes| changes.add(row), (window, cx));
        let spot = self.select_first(cx);
        if is_document {
            self.edit((spot, Some(Kind::Shell)), (window, cx));
        }
    }

    fn select_first(&self, cx: &mut Context<Self>) -> Spot {
        let spot = Spot {
            row: 0,
            path: vec![0],
        };
        if let Some(shown) = &self.shown {
            shown.sheet.clone().select(&spot, cx);
        }
        spot
    }

    /// Without its key, which the server fills in or somebody types.
    pub(super) fn copy_row(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.may_edit((window, cx)) {
            return;
        }
        let selected = self.shown.as_ref().and_then(|it| it.sheet.selected(cx));
        let row = selected.and_then(|spot| self.row_at(spot.row, cx));
        let (Some((_, row)), Ok(key)) = (row, self.key()) else {
            return;
        };
        let columns = self.shown.as_ref().and_then(|it| it.sheet.columns(cx));
        let copy: Row = match columns {
            Some(columns) => {
                let cells = columns.iter().zip(row.iter());
                cells
                    .map(|(column, value)| match key.contains(&column.name) {
                        true => no_value(),
                        false => value.clone(),
                    })
                    .collect()
            }
            None => row.iter().map(without_id).collect(),
        };
        self.change(|changes| changes.add(copy), (window, cx));
        self.select_first(cx);
    }

    pub(super) fn delete_rows(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.may_edit((window, cx)) {
            return;
        }
        let mut positions: Vec<_> = self.selection(cx).iter().map(|it| it.row).collect();
        positions.dedup();
        let now = self.changes.now();
        let rows = positions.into_iter().filter_map(|row| self.row_at(row, cx));
        let rows: Vec<_> = rows.filter(|(id, _)| !now.saved.contains(id)).collect();
        if !rows.is_empty() {
            self.change(|changes| changes.delete(&rows), (window, cx));
        }
    }

    pub(super) fn undo(&mut self, (window, cx): InWindow<'_, '_>) {
        self.notice = None;
        cx.notify();
        // What is only typed is the last thing that somebody did.
        if self.stop_editing((window, cx)).is_some()
            || self.saving.is_some()
            || !self.changes.can_undo()
        {
            return;
        }
        match self.is_reading_others() {
            true => self.say(BEING_READ, cx),
            false => self.change(super::Changes::undo, (window, cx)),
        }
    }

    pub(super) fn what_is_unsaved(&self) -> gpui::SharedString {
        if let Some(Saving {
            stage: Stage::Sent, ..
        }) = self.saving
        {
            return "The changes are still being saved.".into();
        }
        match self.changes.count() {
            0 => "The value you are typing is not saved yet.".into(),
            1 => "1 change is not saved yet.".into(),
            changes => format!("{} are not saved yet.", self.words_for(changes)).into(),
        }
    }

    /// Back to what the server gave.
    pub(super) fn discard(&mut self, (window, cx): InWindow<'_, '_>) {
        self.stop_editing((window, cx));
        self.notice = None;
        self.change(super::Changes::discard, (window, cx));
    }

    /// Takes what is typed. `false` when that cannot be, which the editor then says.
    pub(super) fn finish_typing(&mut self, (window, cx): InWindow<'_, '_>) -> bool {
        let Some(editing) = &self.editing else {
            return true;
        };
        let event = editing.editor.update(cx, CellEditor::result);
        event.is_some_and(|event| self.finish_editing(event, (window, cx)))
    }

    pub(super) fn toggle_access(&mut self, (window, cx): InWindow<'_, '_>) {
        if self.locked() {
            return;
        }
        self.drop_question((window, cx));
        self.access = self.access.toggled();
        self.notice = None;
        cx.notify();
    }
}

fn without_id(document: &Value) -> Value {
    let Value::Document(fields) = document else {
        return document.clone();
    };
    let others = fields.iter().filter(|(name, _)| name != DOCUMENT_ID);
    Value::Document(others.cloned().collect())
}
