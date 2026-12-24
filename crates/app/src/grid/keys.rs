use gpui::{Action, KeyBinding};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::{
    format::Formats,
    selection::{Reach, Step},
};
use crate::actions::{CopyCells, OpenRow};

/// Moves or stretches the selection.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = grid, no_json)]
pub struct StepSelection {
    pub step: Step,
    pub reach: Reach,
}

/// Selects every row.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = grid, no_json)]
pub struct SelectEverything;

/// Copies the selection in the format at this position among the grid's own.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = grid, no_json)]
pub struct CopyIn(pub usize);

/// The table handles some of these keys too, so its context has to be named.
const TABLE: Option<&str> = Some("Grid > DataTable");

/// The JSON view has nothing inside it with keys of its own.
const LIST: Option<&str> = Some("Grid");

pub fn shortcuts() -> Vec<KeyBinding> {
    let steps = [
        ("up", "shift-up", Step::Up),
        ("down", "shift-down", Step::Down),
        ("left", "shift-left", Step::Left),
        ("right", "shift-right", Step::Right),
        ("pageup", "shift-pageup", Step::PageUp),
        ("pagedown", "shift-pagedown", Step::PageDown),
        ("cmd-up", "shift-cmd-up", Step::FirstRow),
        ("cmd-down", "shift-cmd-down", Step::LastRow),
        ("home", "shift-home", Step::FirstColumn),
        ("end", "shift-end", Step::LastColumn),
        ("cmd-left", "shift-cmd-left", Step::FirstColumn),
        ("cmd-right", "shift-cmd-right", Step::LastColumn),
    ];
    [LIST, TABLE]
        .into_iter()
        .flat_map(|context| {
            steps
                .into_iter()
                .flat_map(move |(alone, with_shift, step)| {
                    let to = move |reach| StepSelection { step, reach };
                    [
                        KeyBinding::new(alone, to(Reach::Move), context),
                        KeyBinding::new(with_shift, to(Reach::Extend), context),
                    ]
                })
                .chain([KeyBinding::new("cmd-a", SelectEverything, context)])
        })
        .collect()
}

pub fn copy_menu(menu: PopupMenu, formats: Formats) -> PopupMenu {
    let copy = menu
        .item(PopupMenuItem::new("Copy").action(Box::new(CopyCells)))
        .separator();
    formats
        .iter()
        .enumerate()
        .fold(copy, |menu, (position, format)| {
            menu.item(
                PopupMenuItem::new(format!("Copy as {}", format.name()))
                    .action(Box::new(CopyIn(position))),
            )
        })
        .separator()
        .item(PopupMenuItem::new("Open row").action(Box::new(OpenRow)))
}
