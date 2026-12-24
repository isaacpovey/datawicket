use std::rc::Rc;

use gpui::{ScrollStrategy, SharedString, Task, UniformListScrollHandle};

use super::Suggestion;

/// What the popup shows.
pub struct List {
    pub found: Rc<[Suggestion]>,
    /// Where they come from.
    pub note: Option<SharedString>,
    pub selected: usize,
    pub scroll: UniformListScrollHandle,
    pub describing: Option<Task<()>>,
}

impl List {
    /// Keeps the suggestion that was selected in the list before, wherever it is now.
    pub fn new((found, note): (Vec<Suggestion>, Option<String>), before: Option<Self>) -> Self {
        let selected = before.as_ref().and_then(|list| {
            let selected = list.found.get(list.selected)?;
            found.iter().position(|it| it.is_same(selected))
        });
        let scroll = before.map_or_else(UniformListScrollHandle::new, |list| list.scroll);
        let selected = selected.unwrap_or(0);
        scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
        Self {
            found: found.into(),
            note: note.map(SharedString::from),
            selected,
            scroll,
            describing: None,
        }
    }
}
