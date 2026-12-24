//! Shows documents as a tree of their fields, or as extended JSON that folds. Knows nothing about
//! where they come from.

mod copied;
mod keys;
mod outline;
#[cfg(test)]
mod tests;
mod view;
mod words;

use std::sync::Arc;

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, App, AppContext, BackgroundExecutor, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, ScrollStrategy, SharedString, Task, UniformListScrollHandle,
};

pub use self::{
    copied::is_understood_in_path,
    keys::shortcuts,
    outline::{Notation, Outline},
    words::summary,
};
use self::{
    copied::{Part, copied, document_of, field_path},
    outline::{Branch, Fold, Inside, NodePath, Step, inside, value_at},
    words::type_beside,
};
use crate::{
    console::sentence,
    grid::{Details, LatestCopy, field, one_line},
};

const OPEN_AT_FIRST: usize = 3;

/// A value that takes long to free, and so is freed away from the UI thread.
#[derive(Clone)]
pub struct Shared {
    value: Arc<Value>,
    background: BackgroundExecutor,
}

impl Shared {
    pub fn new(value: Arc<Value>, cx: &App) -> Self {
        Self {
            value,
            background: cx.background_executor().clone(),
        }
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let value = std::mem::replace(&mut self.value, Arc::new(Value::Null));
        self.background.spawn(async move { drop(value) }).detach();
    }
}

pub struct Tree {
    root: Shared,
    outline: Outline,
    selected: Option<NodePath>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    details: Details,
    /// Ends when a node opens or closes, because it would undo that.
    unfolding: Option<Task<()>>,
    /// Why the last thing somebody did had no effect, until the next one.
    problem: Option<SharedString>,
}

impl Tree {
    pub fn new(root: Shared, cx: &mut Context<Self>) -> Self {
        let outline = Outline::at_first((root.value(), OPEN_AT_FIRST));
        Self::with_outline((root, outline), cx)
    }

    /// For an outline that took a while to make.
    pub fn with_outline((root, outline): (Shared, Outline), cx: &mut Context<Self>) -> Self {
        Self {
            root,
            outline,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            details: Details::default(),
            unfolding: None,
            problem: None,
        }
    }

    /// Shows another value in the place of one that had nothing in it, and keeps the keyboard.
    pub fn show(&mut self, root: Shared, cx: &mut Context<Self>) {
        self.outline = Outline::at_first((root.value(), OPEN_AT_FIRST));
        self.root = root;
        self.selected = None;
        self.unfolding = None;
        cx.notify();
    }

    #[cfg(test)]
    pub fn root(&self) -> &Value {
        self.root.value()
    }

    fn select(&mut self, path: NodePath, cx: &mut Context<Self>) {
        let line = self.outline.line_of(self.root.value(), &path);
        self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        self.selected = Some(path);
        self.problem = None;
        cx.notify();
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        let (from, step) = match &self.selected {
            Some(selected) => (selected.clone(), step),
            None => (NodePath::default(), Step::First),
        };
        if let Some(path) = self.outline.stepped(self.root.value(), (&from, step)) {
            self.select(path, cx);
        }
    }

    /// Opens what is selected, or goes to the first thing in it when it is open already.
    fn unfold(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.outline.fold(self.root.value(), &selected) {
            Fold::None => {}
            Fold::Closed => self.toggle(&selected, cx),
            Fold::Open => self.select(selected.child(0), cx),
        }
    }

    /// Looks at every value in there, which can take longer than a frame.
    fn unfold_everything_below(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let (root, notation) = (self.root.clone(), self.outline.notation());
        let everything = cx.background_spawn(async move {
            let value = value_at(root.value(), &selected)?;
            Some((selected, Branch::everything((value, notation))))
        });
        self.unfolding = Some(cx.spawn(async move |tree, cx| {
            let Some((path, everything)) = everything.await else {
                return;
            };
            // The tab was closed.
            tree.update(cx, |tree, cx| {
                tree.outline.put(&path, everything);
                cx.notify();
            })
            .unwrap_or(());
        }));
    }

    /// Closes what is selected, or goes to what it is in.
    fn fold_up(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.outline.fold(self.root.value(), &selected) {
            Fold::Open => self.toggle(&selected, cx),
            Fold::None | Fold::Closed => {
                let parent = selected.parent();
                if let Some(parent) =
                    parent.filter(|it| self.outline.has_line(self.root.value(), it))
                {
                    self.select(parent, cx);
                }
            }
        }
    }

    /// What was selected inside a node that closes gives way to that node.
    fn toggle(&mut self, path: &NodePath, cx: &mut Context<Self>) {
        self.unfolding = None;
        match self.outline.fold(self.root.value(), path) {
            Fold::None => {}
            Fold::Closed => self.outline.open(self.root.value(), path),
            Fold::Open => self.outline.close(path),
        }
        self.selected = self
            .selected
            .take()
            .map(|selected| self.outline.visible(&selected));
        cx.notify();
    }

    /// Writes the text away from the UI thread, because a document can be megabytes long.
    fn copy(&mut self, part: Part, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let (root, notation) = (self.root.clone(), self.outline.notation());
        let written =
            cx.background_spawn(async move { copied((root.value(), notation), (part, &selected)) });
        let task = cx.spawn(async move |tree, cx| match written.await {
            Some(Ok(text)) => {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
            }
            Some(Err(error)) => {
                // The tab was closed.
                tree.update(cx, |tree, cx| {
                    let reason = sentence(&error.to_string());
                    tree.problem = Some(format!("Nothing was copied. {reason}").into());
                    cx.notify();
                })
                .unwrap_or(());
            }
            None => {}
        });
        cx.set_global(LatestCopy { _task: task });
    }

    /// What a filter calls the field that is selected.
    fn selected_path(&self) -> Option<String> {
        field_path(self.root.value(), self.selected.as_ref()?)
    }

    /// Every field of the document that something is selected in.
    pub fn details(tree: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let this = tree.read(cx);
        let root = this.root.value();
        let document = document_of(root, this.selected.as_ref()?)?;
        let row = document.0.first().copied().unwrap_or_default();
        let fields = match inside(value_at(root, &document)?) {
            Inside::Fields(fields) => fields.len(),
            Inside::Nothing | Inside::Items(_) => 1,
        };
        let shown = tree.clone();
        Some(this.details.show((row, fields), move |position, cx| {
            let root = shown.read(cx).root.value();
            let value = value_at(root, &document)?;
            let (name, value) = match inside(value) {
                Inside::Fields(fields) => {
                    let (name, value) = fields.get(position)?;
                    (one_line(name).to_string(), value)
                }
                Inside::Nothing | Inside::Items(_) => ("value".to_owned(), value),
            };
            let column = Column {
                name,
                type_name: type_beside(value).unwrap_or_default().to_owned(),
            };
            Some(field(&column, value, cx.tokens()))
        }))
    }
}

impl Focusable for Tree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
