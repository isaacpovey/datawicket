use gpui::{Action, KeyBinding, actions};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::{Tree, copied::Part, outline::Step};
use crate::actions::{CopyCells, CopyCellsAs, OpenRow};

actions!(tree, [Unfold, UnfoldEverythingBelow, FoldUp]);

/// Moves the selection to another line.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = tree, no_json)]
pub struct StepLine(pub Step);

/// Copies one part of what is selected.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = tree, no_json)]
pub struct CopyPart(pub Part);

pub const CONTEXT: &str = "Tree";

pub fn shortcuts() -> Vec<KeyBinding> {
    let tree = Some(CONTEXT);
    vec![
        KeyBinding::new("up", StepLine(Step::Up), tree),
        KeyBinding::new("down", StepLine(Step::Down), tree),
        KeyBinding::new("pageup", StepLine(Step::PageUp), tree),
        KeyBinding::new("pagedown", StepLine(Step::PageDown), tree),
        KeyBinding::new("cmd-up", StepLine(Step::First), tree),
        KeyBinding::new("cmd-down", StepLine(Step::Last), tree),
        KeyBinding::new("home", StepLine(Step::First), tree),
        KeyBinding::new("end", StepLine(Step::Last), tree),
        KeyBinding::new("right", Unfold, tree),
        KeyBinding::new("alt-right", UnfoldEverythingBelow, tree),
        KeyBinding::new("left", FoldUp, tree),
        KeyBinding::new("space", OpenRow, tree),
        KeyBinding::new("cmd-c", CopyCells, tree),
        KeyBinding::new("alt-cmd-c", CopyCellsAs, tree),
    ]
}

pub fn copy_menu(menu: PopupMenu, tree: &Tree) -> PopupMenu {
    let copy = |name: &'static str, part| PopupMenuItem::new(name).action(Box::new(CopyPart(part)));
    menu.item(copy("Copy value", Part::Value))
        .item(copy("Copy path", Part::Path).disabled(tree.selected_path().is_none()))
        .item(copy("Copy document", Part::Document))
        .separator()
        .item(PopupMenuItem::new("Open document").action(Box::new(OpenRow)))
}
