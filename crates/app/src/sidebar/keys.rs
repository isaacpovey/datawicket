use gpui::{Action, KeyBinding, actions};

use super::landing::Direction;
use crate::actions::OpenStructure;

actions!(
    sidebar,
    [
        SelectAbove,
        SelectBelow,
        Unfold,
        FoldUp,
        OpenSelected,
        EditConnection,
        Rename,
        Duplicate,
        Delete,
        ShortenFilter,
        ClearFilter,
    ]
);

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = sidebar, no_json)]
pub struct MoveOnePlace(pub Direction);

pub const CONTEXT: &str = "Connections";

pub fn shortcuts() -> Vec<KeyBinding> {
    // The box a name is typed in is inside the list and has its own use for most of these.
    let list = Some("Connections && !Renaming");
    vec![
        KeyBinding::new("up", SelectAbove, list),
        KeyBinding::new("down", SelectBelow, list),
        KeyBinding::new("right", Unfold, list),
        KeyBinding::new("left", FoldUp, list),
        KeyBinding::new("enter", OpenSelected, list),
        KeyBinding::new("alt-enter", OpenStructure, list),
        KeyBinding::new("cmd-e", EditConnection, list),
        KeyBinding::new("f2", Rename, list),
        KeyBinding::new("cmd-d", Duplicate, list),
        KeyBinding::new("cmd-backspace", Delete, list),
        KeyBinding::new("alt-up", MoveOnePlace(Direction::Up), list),
        KeyBinding::new("alt-down", MoveOnePlace(Direction::Down), list),
        KeyBinding::new("backspace", ShortenFilter, list),
        KeyBinding::new("escape", ClearFilter, list),
    ]
}
