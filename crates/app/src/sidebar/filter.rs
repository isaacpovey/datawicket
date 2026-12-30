use gpui::{App, Context, KeyDownEvent};

use super::{
    Sidebar,
    rows::{FolderRow, Row},
};

impl Sidebar {
    pub(super) fn type_into_filter(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let typed = keystroke.key_char.as_ref().filter(|typed| {
            !(modifiers.platform || modifiers.control || modifiers.function)
                && !typed.chars().any(char::is_control)
        });
        if let Some(typed) = typed
            && self.renaming.is_none()
        {
            let filter = format!("{}{typed}", self.filter);
            self.filter_by(filter.trim_start().to_owned(), cx);
            cx.stop_propagation();
        }
    }

    /// Selects the first row with a name that matches, so that Return opens it.
    pub(super) fn filter_by(&mut self, filter: String, cx: &mut Context<Self>) {
        self.filter = filter;
        self.waits_for = None;
        self.state_changed(cx);
        let wanted = self.filter.to_lowercase();
        let found = self
            .rows
            .iter()
            .find(|row| self.name_of(row, cx).to_lowercase().contains(&wanted));
        if let Some(found) = found.filter(|_| !self.filter.is_empty()) {
            self.select(found.key(), cx);
        }
    }

    fn name_of(&self, row: &Row, cx: &App) -> String {
        match row {
            Row::Folder(FolderRow { name, .. }) => name.to_string(),
            Row::Connection { id, .. } => self
                .saved(cx)
                .connection(*id)
                .map(|it| it.saved.name.clone())
                .unwrap_or_default(),
            Row::Object { object, .. } => object.name.to_string(),
            Row::Note { .. } | Row::ChangedOutside(_) => String::new(),
        }
    }

    pub(super) fn shorten_filter(&mut self, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        filter.pop();
        self.filter_by(filter, cx);
    }
}
