use std::{collections::HashMap, mem, sync::Arc, time::Duration};

use datawicket_core::{engine::Returned, operation::Operation, value::Value};
use gpui::{
    App, AppContext, BackgroundExecutor, Context, Entity, FocusHandle, Focusable, KeyBinding,
    ScrollStrategy, UniformListScrollHandle, Window, actions,
};

use super::operations::{Done, Gave, Line, Operations};
use crate::{
    console::{count, grouped},
    tree::{Shared, Tree},
};

actions!(operations, [SelectAbove, SelectBelow, OpenSelected, Back]);

pub fn shortcuts() -> Vec<KeyBinding> {
    // What an operation returned is a tree, which has its own use for the arrows.
    let list = Some("Operations && !Opened");
    vec![
        KeyBinding::new("up", SelectAbove, list),
        KeyBinding::new("down", SelectBelow, list),
        KeyBinding::new("right", OpenSelected, list),
        KeyBinding::new("enter", OpenSelected, list),
        KeyBinding::new("space", OpenSelected, list),
        KeyBinding::new("escape", Back, Some("Operations && Opened")),
    ]
}

/// What a script asked of the database, or one of those operations with what it returned.
pub struct OperationsPanel {
    pub(super) operations: Operations,
    /// `None` until they are needed again after a change.
    lines: Option<Vec<Line>>,
    /// By the operation's place among all of them.
    returned: HashMap<usize, Arc<Value>>,
    selected: Option<Selected>,
    pub(super) opened: Option<Opened>,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) focus: FocusHandle,
    background: BackgroundExecutor,
}

/// Lines come and go while the script runs, so this is not the number of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selected {
    Operation(usize),
    More(usize),
}

pub struct Opened {
    pub(super) operation: usize,
    pub returned: Entity<Tree>,
}

pub struct Finished {
    pub affected: Option<u64>,
    pub took: Duration,
    pub returned: Option<Returned>,
}

impl From<Line> for Selected {
    fn from(line: Line) -> Self {
        match line {
            Line::Operation(place) => Self::Operation(place),
            Line::More { kind, .. } => Self::More(kind),
        }
    }
}

impl OperationsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            operations: Operations::default(),
            lines: None,
            returned: HashMap::new(),
            selected: None,
            opened: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            background: cx.background_executor().clone(),
        }
    }

    pub fn start(&mut self, (index, operation): (usize, Operation), cx: &mut Context<Self>) {
        self.operations.start(index, operation);
        self.changed(cx);
    }

    pub fn finish(&mut self, (index, finished): (usize, Finished), cx: &mut Context<Self>) {
        let Finished {
            affected,
            took,
            returned,
        } = finished;
        let (count, values) = returned.map_or((0, vec![]), |it| (it.count, it.values));
        let done = Done {
            affected,
            took,
            count,
            kept: u64::try_from(values.len()).unwrap_or(u64::MAX),
            gave: Gave::of(&values),
        };
        let place = self.operations.finish(index, done);
        self.returned
            .extend(place.map(|place| (place, Arc::new(Value::Array(values)))));
        if let Some(opened) = &self.opened
            && place == Some(opened.operation)
        {
            let returned = self.returned(opened.operation, cx);
            opened
                .returned
                .update(cx, |tree, cx| tree.show(returned, cx));
        }
        self.changed(cx);
    }

    /// The run is over, whether every operation ended or not.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        self.operations.end();
        self.changed(cx);
    }

    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    #[cfg(test)]
    pub fn has_ended(&self) -> bool {
        self.operations.has_ended()
    }

    pub fn shown_operation(&self) -> Option<&Opened> {
        self.opened.as_ref()
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.lines = None;
        cx.notify();
    }

    pub(super) fn lines(&mut self) -> &[Line] {
        self.lines.get_or_insert_with(|| self.operations.lines())
    }

    /// The line of what is selected, which may since have joined the others of its kind.
    pub(super) fn selected_line(&mut self) -> Option<usize> {
        let selected = self.selected?;
        let lines = self.lines();
        let line_of = |wanted| {
            lines
                .iter()
                .position(|line| Selected::from(*line) == wanted)
        };
        if let Some(line) = line_of(selected) {
            return Some(line);
        }
        let kind = match selected {
            Selected::More(kind) => kind,
            Selected::Operation(place) => self.operations.get(place)?.kind,
        };
        self.lines()
            .iter()
            .position(|line| Selected::from(*line) == Selected::More(kind))
    }

    pub(super) fn select(&mut self, line: usize, cx: &mut Context<Self>) {
        self.selected = self.lines().get(line).copied().map(Selected::from);
        self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(super) fn select_above(&mut self, cx: &mut Context<Self>) {
        let line = self.selected_line().map_or(0, |it| it.saturating_sub(1));
        self.select(line, cx);
    }

    pub(super) fn select_below(&mut self, cx: &mut Context<Self>) {
        let next = self.selected_line().map_or(0, |line| line + 1);
        let last = self.lines().len().saturating_sub(1);
        self.select(next.min(last), cx);
    }

    /// Opens an operation, or shows the ones that were only counted.
    pub(super) fn open_selected(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let Some(position) = self.selected_line() else {
            return;
        };
        match self.lines().get(position).copied() {
            Some(Line::Operation(place)) => {
                self.opened = self.opened(place, cx);
                if let Some(opened) = &self.opened {
                    opened.returned.focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            }
            Some(Line::More { kind, .. }) => {
                self.operations.show_every(kind);
                self.changed(cx);
                self.select(position, cx);
            }
            None => {}
        }
    }

    fn opened(&self, operation: usize, cx: &mut Context<Self>) -> Option<Opened> {
        self.operations.get(operation)?;
        let returned = self.returned(operation, cx);
        Some(Opened {
            operation,
            returned: cx.new(|cx| Tree::new(returned, cx)),
        })
    }

    /// Nothing while it runs.
    fn returned(&self, operation: usize, cx: &App) -> Shared {
        let nothing = || Arc::new(Value::Array(vec![]));
        let returned = self.returned.get(&operation).cloned();
        Shared::new(returned.unwrap_or_else(nothing), cx)
    }

    pub(super) fn back(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        self.opened = None;
        self.focus.focus(window, cx);
        cx.notify();
    }
}

/// Freeing everything a script read can take longer than a frame.
impl Drop for OperationsPanel {
    fn drop(&mut self) {
        let returned = mem::take(&mut self.returned);
        self.background
            .spawn(async move { drop(returned) })
            .detach();
    }
}

impl Focusable for OperationsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What it did, in as few words as fit.
pub(super) fn outcome(done: &Done) -> String {
    match (done.affected, done.gave) {
        (Some(changed), _) => format!("{} changed", grouped(changed)),
        (None, Gave::Documents) => count(done.count, "doc"),
        (None, Gave::Values) => count(done.count, "value"),
    }
}
