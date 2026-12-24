//! A box to search in and the list it searches. The keyboard stays in the box.

use datawicket_ui::{ActiveTokens, FIELD_HEIGHT, FIELD_RADIUS, Icon, IconName, Selection};
use gpui::{
    App, Div, Entity, InteractiveElement, IntoElement, KeyBinding, ScrollStrategy, Stateful,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, accesskit::Role, actions, div, px,
};
use gpui_component::input::{Input, InputState};

use crate::actions::OpenStructure;

actions!(
    search_list,
    [
        SelectPrevious,
        SelectNext,
        OpenSelected,
        OpenInConsole,
        Rename,
        Delete,
        Leave,
    ]
);

/// For the element around the box and the list.
pub fn key_context(typed: &str) -> &'static str {
    match typed.is_empty() {
        true => "SearchList",
        false => "SearchList Typed",
    }
}

pub fn shortcuts() -> Vec<KeyBinding> {
    // Only while the keyboard is in the box, because Return also presses the buttons beside it.
    let in_the_box = Some("SearchList > Input");
    vec![
        KeyBinding::new("up", SelectPrevious, in_the_box),
        KeyBinding::new("down", SelectNext, in_the_box),
        KeyBinding::new("enter", OpenSelected, in_the_box),
        KeyBinding::new("cmd-enter", OpenInConsole, in_the_box),
        KeyBinding::new("alt-enter", OpenStructure, in_the_box),
        KeyBinding::new("f2", Rename, in_the_box),
        KeyBinding::new("escape", Leave, in_the_box),
        // With text in the box, the key deletes the text.
        KeyBinding::new(
            "cmd-backspace",
            Delete,
            Some("(SearchList && !Typed) > Input"),
        ),
    ]
}

/// Where the keyboard is in a list. It stays on its item when the list changes.
pub struct Cursor<Id> {
    /// What each row is. Empty while the list is for other words than the ones in the box, so that
    /// nothing in it can be opened.
    rows: Vec<Id>,
    position: usize,
    pub scroll: UniformListScrollHandle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
}

impl<Id> Default for Cursor<Id> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            position: 0,
            scroll: UniformListScrollHandle::default(),
        }
    }
}

impl<Id: PartialEq> Cursor<Id> {
    /// For when other words are typed.
    pub fn start_over(&mut self) {
        self.rows.clear();
        self.select(0);
    }

    /// When the selected item is gone, the one that took its place is selected.
    pub fn list(&mut self, rows: Vec<Id>) {
        let selected = self.rows.get(self.position);
        self.position = selected
            .and_then(|selected| rows.iter().position(|row| row == selected))
            .unwrap_or_else(|| self.position.min(rows.len().saturating_sub(1)));
        self.rows = rows;
    }

    pub fn step(&mut self, step: Step) {
        self.select(match step {
            Step::Previous => self.position.saturating_sub(1),
            Step::Next => self.position + 1,
        });
    }

    /// The last row when there are fewer.
    pub fn select(&mut self, position: usize) {
        self.position = position.min(self.rows.len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.position, ScrollStrategy::Nearest);
    }

    /// The row to point out.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The row to open.
    pub fn selected(&self) -> Option<usize> {
        (!self.rows.is_empty()).then_some(self.position)
    }
}

pub fn search_box(
    (input, label): (&Entity<InputState>, &'static str),
    cx: &App,
) -> impl IntoElement + use<> {
    let tokens = cx.tokens();
    Input::new(input)
        .aria_label(label)
        .prefix(Icon::from(IconName::Search).size(px(14.)))
        .h(FIELD_HEIGHT)
        .w(px(320.))
        .px(px(10.))
        .rounded(FIELD_RADIUS)
        .bg(tokens.background)
}

/// A row of a page, with a line below it.
pub fn list_row((position, selection): (usize, Selection), cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    let row = div()
        .id(position)
        .role(Role::ListBoxOption)
        .aria_selected(selection == Selection::Selected)
        .w_full()
        .h(px(44.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(16.))
        .border_b_1()
        .border_color(tokens.line);
    match selection {
        Selection::Selected => row.bg(tokens.selected),
        Selection::Unselected => row.hover(|style| style.bg(tokens.hover)),
    }
}
