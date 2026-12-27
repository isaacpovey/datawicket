//! Reads what somebody else made of a row, and goes on from there.

use datawicket_core::browse::{Condition, Test};
use gpui::Context;

use super::{
    DataView, InWindow,
    ask::{AskError, Fetched},
    changes::{Edited, RowId, Touched, is_same_row},
    conflict::{Conflict, Found, merged},
    reading::in_words,
    saving::{Saving, Stage},
    spot::Spot,
};
use crate::{grid::Row, read_route::ReadRoute};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Goes on with what was picked, or deletes the row anyway.
    Mine,
    /// Leaves the row as somebody else made it.
    Theirs,
}

const OTHER_COLUMNS: &str = "The columns of this table were changed. Refresh to go on.";
const OTHER_PARTS: &str = "Somebody else changed other parts of a row. Save again to add yours.";
/// It was changed and changed back, for example.
const SEEN_BEFORE: &str =
    "The server says that a row was changed, but it holds what you see. Save again.";
const NOT_READ: &str = "Somebody else changed a row, and what it holds now could not be read";
const CHANGED_AGAIN: &str = "You changed this row again. Save again to compare it.";

impl DataView {
    /// Reads the row as it is now. `done` says what was saved before it.
    pub(super) fn look_at_conflict(
        &mut self,
        (id, done): (RowId, String),
        (window, cx): InWindow<'_, '_>,
    ) {
        let RowId::Loaded(position) = id else {
            return;
        };
        let Some(Touched { before, .. }) = self.changes.now().touched.get(&position) else {
            return;
        };
        let key = self.with_rows(|rows| rows.key_of(before), cx);
        let conditions = key.unwrap_or_default().into_iter();
        let conditions = conditions.map(|(name, value)| Condition {
            path: vec![name],
            test: Test::Is(value),
        });
        let row = self
            .place_on(ReadRoute::Writer)
            .row_where(conditions.collect());
        let row = self.services.bridge.run(row);
        let work = cx.spawn_in(window, async move |view, cx| {
            let row = row.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.finish_looking((position, row, done), (window, cx));
            })
            .unwrap_or(());
        });
        self.saving = Some(Saving {
            stage: Stage::Comparing,
            _work: work,
        });
    }

    fn finish_looking(
        &mut self,
        (position, row, done): (usize, Result<Fetched, AskError>, String),
        (window, cx): InWindow<'_, '_>,
    ) {
        self.saving = None;
        match row {
            Ok(row) => self.compare((position, row, &done), (window, cx)),
            Err(error) => {
                let words = in_words(NOT_READ, (&error, "Save again to look once more."));
                self.say(done + &words, cx);
            }
        }
    }

    fn compare(
        &mut self,
        (position, fetched, done): (usize, Fetched, &str),
        (window, cx): InWindow<'_, '_>,
    ) {
        let Some(mine) = self.changes.now().touched.get(&position).cloned() else {
            return;
        };
        let sheet = self.shown.as_ref().map(|shown| &shown.sheet);
        if sheet.and_then(|sheet| sheet.columns(cx)) != fetched.columns.as_deref() {
            return self.say(format!("{done}{OTHER_COLUMNS}"), cx);
        }
        let now = fetched.rows.into_iter().next().map(Row::from);
        let Some(found) = self.with_rows(|rows| Found::new(rows, (&mine, now)), cx) else {
            return;
        };
        if let Found::Changed { now, clashes } = &found
            && clashes.is_empty()
        {
            // Only what I did not touch is different, or somebody did the same.
            let after = self.with_rows(|rows| merged(rows, (&mine, now, &[])), cx);
            self.start_over((position, now.clone(), after), (window, cx));
            let words = match self.changes.now().touched.contains_key(&position) {
                true if is_same_row(&mine.before, now) => SEEN_BEFORE,
                true => OTHER_PARTS,
                false => "Somebody else already made the same change.",
            };
            return self.say(format!("{done}{words}"), cx);
        }
        self.notice = None;
        if !done.is_empty() {
            self.say(done.trim_end().to_owned(), cx);
        }
        self.show_conflict(Conflict { position, found }, cx);
    }

    fn show_conflict(&mut self, conflict: Conflict, cx: &mut Context<Self>) {
        if let Some(shown) = &self.shown {
            let row = RowId::Loaded(conflict.position);
            let row = self.changes.now().position_of(row);
            let path = vec![0];
            shown.sheet.clone().select(&Spot { row, path }, cx);
        }
        self.conflict = Some(conflict);
        cx.notify();
    }

    /// Goes on from what the server has now. Without changes the row is as it is there.
    fn start_over(
        &mut self,
        (position, now, after): (usize, Row, Option<Row>),
        (window, cx): InWindow<'_, '_>,
    ) {
        let mut before = self.changes.now().clone();
        if let Some(touched) = before.touched.get_mut(&position) {
            touched.before = now.clone();
        }
        self.changes.start_from(position, (now, after));
        self.after_resolving(&before, (window, cx));
    }

    fn after_resolving(&mut self, before: &Edited, (window, cx): InWindow<'_, '_>) {
        self.conflict = None;
        self.follow_changes(before, cx);
        self.plan((window, cx));
        if self.changes.is_empty() {
            self.read_shown_again((window, cx));
        }
    }

    pub(super) fn resolve(&mut self, resolution: Resolution, (window, cx): InWindow<'_, '_>) {
        // What is typed belongs to a row that may be read again now.
        if self.conflict.is_none() || !self.finish_typing((window, cx)) {
            return;
        }
        let Some(Conflict { position, found }) = self.conflict.take() else {
            return self.say(CHANGED_AGAIN, cx);
        };
        self.notice = None;
        let (now, after) = match (found, resolution) {
            (Found::Gone, _) => {
                let before = self.changes.now().clone();
                self.changes.give_up(RowId::Loaded(position));
                return self.after_resolving(&before, (window, cx));
            }
            (Found::ToDelete { now, .. }, Resolution::Mine) => (now, None),
            (Found::ToDelete { now, .. } | Found::Changed { now, .. }, Resolution::Theirs) => {
                (now.clone(), Some(now))
            }
            (Found::Changed { now, clashes }, Resolution::Mine) => {
                let mine = self.changes.now().touched.get(&position);
                let after = mine.and_then(|mine| {
                    self.with_rows(|rows| merged(rows, (mine, &now, &clashes)), cx)
                });
                (now, after)
            }
        };
        self.start_over((position, now, after), (window, cx));
    }
}
