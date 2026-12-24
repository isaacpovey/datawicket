//! What the engine would send for the changes there are now.

use std::{rc::Rc, sync::Arc};

use datawicket_core::edit::RowEdit;
use gpui::{AppContext, Entity, Pixels, SharedString, Task};
use gpui_component::input::EditorState;

use super::{DataView, InWindow, ask::AskError, changes::RowId, edits::Rows};
use crate::console::{count, sentence};

/// More would not be read, and is slow to lay out.
const STATEMENTS_SHOWN: usize = 20;
const CHARACTERS_SHOWN: usize = 2_000;

pub struct Planned {
    pub text: Entity<EditorState>,
    /// The characters in each line of it.
    lines: Vec<usize>,
    /// Statements that are not shown.
    pub hidden: usize,
    pub plan: Plan,
}

pub enum Plan {
    Nothing,
    /// The text is still about the changes before.
    Asking {
        _work: Task<()>,
    },
    /// Only these are saved, so that nothing is sent that was not shown.
    Shown(Rc<Edits>),
    Failed(SharedString),
}

pub struct Edits {
    pub ids: Vec<RowId>,
    pub edits: Arc<[RowEdit]>,
    pub statements: Vec<String>,
}

impl Planned {
    pub fn new(language: &'static str, (window, cx): InWindow<'_, '_>) -> Self {
        let text = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(false)
                .active_line_only_when_focused(true)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(true)
        });
        Self {
            text,
            lines: Vec::new(),
            hidden: 0,
            plan: Plan::Nothing,
        }
    }

    pub fn forget(&mut self) {
        self.lines.clear();
        self.hidden = 0;
        self.plan = Plan::Nothing;
    }

    /// How many lines the text takes where so many characters fit into one.
    pub fn height(&self, characters: usize) -> usize {
        let lines = self.lines.iter();
        lines.map(|it| it.div_ceil(characters.max(1)).max(1)).sum()
    }

    pub fn problem(&self) -> Option<&SharedString> {
        match &self.plan {
            Plan::Failed(problem) => Some(problem),
            Plan::Nothing | Plan::Asking { .. } | Plan::Shown(_) => None,
        }
    }
}

/// How many characters of the statements surely fit into one line.
pub fn characters_in(width: Pixels) -> usize {
    const WIDEST: f32 = 8.;
    usize::from(width / WIDEST)
}

fn shortened(statements: &[String]) -> String {
    let shown = statements.iter().take(STATEMENTS_SHOWN).map(|statement| {
        let cut = statement.char_indices().nth(CHARACTERS_SHOWN);
        cut.map_or_else(
            || format!("{statement};"),
            |(end, _)| {
                let (shown, left_out) = statement.split_at(end);
                let left_out = u64::try_from(left_out.chars().count()).unwrap_or(u64::MAX);
                format!("{shown}… and {}", count(left_out, "more character"))
            },
        )
    });
    shown.collect::<Vec<_>>().join("\n")
}

impl DataView {
    pub(super) fn plan(&mut self, (window, cx): InWindow<'_, '_>) {
        cx.notify();
        let edits = self.with_rows(|rows: &Rows<'_>| rows.edits(self.changes.now()), cx);
        let edits = edits.unwrap_or_default();
        if edits.is_empty() {
            return self.planned.forget();
        }
        let (ids, edits): (Vec<_>, Vec<_>) = edits.into_iter().unzip();
        let edits: Arc<[_]> = edits.into();
        let planned = self.services.bridge.run(self.place().plan(edits.clone()));
        let work = cx.spawn_in(window, async move |view, cx| {
            let planned = planned.await.unwrap_or(Err(AskError::NoAnswer));
            let planned = planned.map(|statements| Edits {
                ids,
                edits,
                statements,
            });
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.show_planned(planned, (window, cx));
            })
            .unwrap_or(());
        });
        self.planned.plan = Plan::Asking { _work: work };
    }

    fn show_planned(&mut self, planned: Result<Edits, AskError>, (window, cx): InWindow<'_, '_>) {
        cx.notify();
        self.planned.forget();
        let edits = match planned {
            Ok(edits) => edits,
            Err(error) => {
                self.planned.plan = Plan::Failed(sentence(&error.to_string()).into());
                return;
            }
        };
        let text = shortened(&edits.statements);
        self.planned.lines = text.lines().map(|line| line.chars().count()).collect();
        self.planned.hidden = edits.statements.len().saturating_sub(STATEMENTS_SHOWN);
        self.planned.plan = Plan::Shown(Rc::new(edits));
        self.planned
            .text
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn a_long_plan_is_shortened_and_says_so() {
        let long = "é".repeat(CHARACTERS_SHOWN + 1);
        let shown = shortened(&vec![long; STATEMENTS_SHOWN + 1]);
        assert_eq!(shown.lines().count(), STATEMENTS_SHOWN);
        assert!(shown.lines().all(|line| line.ends_with("1 more character")));
        assert_eq!(shortened(&["SELECT 1".to_owned()]), "SELECT 1;");
    }

    #[test]
    fn a_wide_window_holds_more_characters() {
        for (width, expected) in [(0., 0), (7., 0), (800., 100)] {
            assert_eq!(characters_in(px(width)), expected);
        }
    }
}
