//! What a script gave back: its named values, and what each of its operations read.

mod documents;
mod fields;
mod operations;
mod panel;
mod panel_view;
#[cfg(test)]
mod tests;

use std::{cell::Cell, sync::Arc};

use datawicket_core::{engine::RunEvent, value::Value};
use gpui::{AnyElement, App, AppContext, Entity, FocusHandle, Focusable, Window};

use self::panel::{Finished, OperationsPanel};
pub use self::{
    documents::{Documents, Layout},
    fields::{ExtendedJson, Fields, has_repeated_field, items},
    panel::shortcuts,
};
use crate::tree::{Shared, Tree};

/// What one script did and left.
pub struct Script {
    pub panel: Entity<OperationsPanel>,
    pub named: Vec<Named>,
    details_of: Cell<Pane>,
}

/// A variable or the last expression.
pub struct Named {
    pub name: Name,
    /// Of a list.
    pub count: Option<u64>,
    is_document: bool,
    pub documents: Entity<Documents>,
}

/// Finds the same value again when the script runs once more for an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub label: String,
    /// Among everything the script reported under this label.
    pub place: usize,
}

/// Where the selection in the details panel was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Documents,
    Operation,
}

impl Script {
    pub fn new(cx: &mut App) -> Self {
        Self {
            panel: cx.new(OperationsPanel::new),
            named: vec![],
            details_of: Cell::new(Pane::Documents),
        }
    }

    /// Gives back what every console shows in the same way.
    pub fn take(&mut self, event: RunEvent, (layout, cx): (Layout, &mut App)) -> Option<RunEvent> {
        match event {
            RunEvent::Started { index, operation } => {
                self.panel
                    .update(cx, |panel, cx| panel.start((index, operation), cx));
                None
            }
            RunEvent::OperationDone {
                index,
                affected,
                took,
                returned,
            } => {
                let finished = Finished {
                    affected,
                    took,
                    returned,
                };
                self.panel
                    .update(cx, |panel, cx| panel.finish((index, finished), cx));
                None
            }
            RunEvent::Result { label, value } => {
                self.keep((label, value), (layout, cx));
                None
            }
            RunEvent::Columns(_)
            | RunEvent::Rows(_)
            | RunEvent::MoreItems(_)
            | RunEvent::Print(_)
            | RunEvent::Notice(_)
            | RunEvent::OperationUndone { .. }
            | RunEvent::Finished(_) => Some(event),
        }
    }

    pub fn end(&self, cx: &mut App) {
        self.panel.update(cx, OperationsPanel::end);
    }

    fn keep(&mut self, (label, value): (String, Value), (layout, cx): (Layout, &mut App)) {
        let place = self
            .named
            .iter()
            .filter(|it| it.name.label == label)
            .count();
        let is_list = matches!(value, Value::Array(_));
        let count = is_list.then(|| u64::try_from(items(&value).len()).unwrap_or(u64::MAX));
        let is_document = matches!(value, Value::Document(_));
        let root = Shared::new(Arc::new(value), cx);
        self.named.push(Named {
            name: Name { label, place },
            count,
            is_document,
            documents: cx.new(|cx| Documents::new((root, layout), cx)),
        });
    }

    pub fn latest(&self, label: &str) -> Option<usize> {
        self.named.iter().rposition(|it| it.name.label == label)
    }

    /// To look at first: the last one that holds documents.
    pub fn best(&self) -> Option<usize> {
        let has_documents = |named: &Named| named.is_document || named.count.is_some();
        let last = self.named.len().checked_sub(1);
        self.named.iter().rposition(has_documents).or(last)
    }

    /// Of the documents on screen or of what an operation returned, whichever was used last.
    pub fn details(
        &self,
        documents: Option<&Entity<Documents>>,
        (window, cx): (&Window, &App),
    ) -> Option<AnyElement> {
        let opened = self.panel.read(cx).shown_operation();
        let has_focus = |focus: FocusHandle| focus.contains_focused(window, cx);
        if opened.is_some_and(|it| has_focus(it.returned.focus_handle(cx))) {
            self.details_of.set(Pane::Operation);
        } else if documents.is_some_and(|it| has_focus(it.focus_handle(cx))) {
            self.details_of.set(Pane::Documents);
        }
        match (self.details_of.get(), opened) {
            (Pane::Operation, Some(opened)) => Tree::details(&opened.returned, cx),
            (Pane::Operation, None) | (Pane::Documents, _) => documents?.read(cx).details(cx),
        }
    }
}
