//! What points at a row by its place, and what becomes of that when other rows come there.

use datawicket_core::value::Value;
use gpui::{App, Context};

use super::{DataView, changes::Changes};

impl DataView {
    /// Where the selected rows start among others. `None` unless all of them are there, one after
    /// the other as before.
    pub(super) fn selected_among(&self, rows: &[Vec<Value>], cx: &App) -> Option<usize> {
        let sheet = &self.shown.as_ref()?.sheet;
        let selected = sheet.selected_rows(cx)?;
        let before: Vec<_> = selected.filter_map(|row| sheet.values(row, cx)).collect();
        let first = before.first()?;
        let place = |from: &super::Rows<'_>| {
            let place = rows.iter().position(|row| from.have_same_key(first, row))?;
            let now = rows.get(place..place + before.len())?;
            let mut pairs = before.iter().zip(now);
            pairs
                .all(|(before, now)| from.have_same_key(before, now))
                .then_some(place)
        };
        self.with_rows(place, cx).flatten()
    }

    /// Before the rows on screen go away.
    pub(super) fn forget_places(&mut self, cx: &mut Context<Self>) {
        self.changes = Changes::default();
        self.conflict = None;
        self.planned.forget();
        self.linked.forget();
        self.editing = None;
        if let Some(shown) = &self.shown {
            shown.sheet.clone().edit_in(None, cx);
        }
    }
}
