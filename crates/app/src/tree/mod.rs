//! Shows documents as a tree of their fields, or as extended JSON that folds. Knows nothing about
//! where they come from.

mod copied;
mod keys;
mod outline;
mod same_place;
#[cfg(test)]
mod tests;
mod view;
mod words;

use std::{collections::BTreeMap, sync::Arc};

use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::ActiveTokens;
use gpui::{
    AnyElement, AnyView, App, AppContext, BackgroundExecutor, ClipboardItem, Context, Entity,
    EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Task,
    UniformListScrollHandle,
};

pub use self::{
    copied::is_understood_in_path,
    keys::shortcuts,
    outline::{Moved, NodePath, Notation, Outline},
    words::summary,
};
use self::{
    copied::{Part, copied, document_of, field_path},
    outline::{Branch, Fold, Inside, Step, inside, value_at},
    same_place::Steps,
    words::type_beside,
};
use crate::{
    console::sentence,
    grid::{Details, LatestCopy, MoreInMenu, RowMark, field, one_line},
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
    /// By the position of a document.
    marks: BTreeMap<usize, RowMark>,
    /// Stands in the place of a value.
    editor: Option<(NodePath, AnyView)>,
    more_in_menu: Option<MoreInMenu>,
}

/// For whoever owns the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeEvent {
    /// The last documents are about to come into view.
    NearEnd,
    /// Changes what is selected with the keyboard.
    Edit,
}

impl EventEmitter<TreeEvent> for Tree {}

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
            marks: BTreeMap::new(),
            editor: None,
            more_in_menu: None,
        }
    }

    pub fn add_to_menu(&mut self, more: MoreInMenu) {
        self.more_in_menu = Some(more);
    }

    pub fn mark(&mut self, marks: BTreeMap<usize, RowMark>, cx: &mut Context<Self>) {
        self.marks = marks;
        cx.notify();
    }

    /// Puts something in the place of a value, or takes it away again.
    pub fn edit_in(&mut self, editor: Option<(NodePath, AnyView)>, cx: &mut Context<Self>) {
        self.editor = editor;
        cx.notify();
    }

    /// The documents of a list. A single one is in no list.
    pub fn documents(&self) -> &[Value] {
        match inside(self.root.value()) {
            Inside::Items(items) => items,
            Inside::Nothing | Inside::Fields(_) => &[],
        }
    }

    pub fn selected(&self) -> Option<&NodePath> {
        self.selected.as_ref()
    }

    /// What is open stays open, and what is on screen stays where it is.
    pub fn change_documents(
        &mut self,
        (change, moved): (impl FnOnce(&mut Vec<Value>), &Moved),
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected.take();
        let below = selected.and_then(|path| Steps::to(self.root.value(), &path));
        if let Value::Array(documents) = Arc::make_mut(&mut self.root.value) {
            change(documents);
        }
        self.unfolding = None;
        self.outline.follow(self.root.value(), moved);
        self.selected = below.zip(moved.selected).map(|(below, at)| {
            let path = below.within((at, self.root.value()));
            let path = path.filter(|path| self.outline.visible(path) == *path);
            // Another field around it would be more than was selected.
            path.unwrap_or_else(|| NodePath(vec![at]))
        });
        cx.notify();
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

    /// With nothing selected.
    pub fn go_to_top(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn select(&mut self, path: NodePath, cx: &mut Context<Self>) {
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
