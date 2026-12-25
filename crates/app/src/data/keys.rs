use gpui::{KeyBinding, actions};
use gpui_component::input::Undo;

use crate::{
    actions::{CancelEdit, EditCell},
    search_list::{SelectNext, SelectPrevious},
};

actions!(
    data,
    [
        SetNull,
        AddRow,
        CopyRow,
        DeleteRows,
        FilterByValue,
        LeaveOutValue,
        OpenLinkedRow,
        EditAsText,
        /// Takes what was typed or chosen.
        FinishEdit,
    ]
);

/// Around the whole view.
pub const VIEW: &str = "Data";
/// Around what is typed in the place of a value.
pub const EDITOR: &str = "CellEditor";
/// Around a list to choose a value from.
pub const CHOICES: &str = "CellChoices";

pub fn shortcuts() -> Vec<KeyBinding> {
    let rows = ["Data > Grid", "Data > Tree"].into_iter().flat_map(|rows| {
        let rows = Some(rows);
        [
            KeyBinding::new("alt-backspace", SetNull, rows),
            KeyBinding::new("cmd-backspace", DeleteRows, rows),
            KeyBinding::new("cmd-d", CopyRow, rows),
            KeyBinding::new("cmd-z", Undo, rows),
        ]
    });
    let typing = Some("CellEditor > Input");
    let choosing = Some(CHOICES);
    let others = [
        KeyBinding::new("enter", EditCell, Some("Data > Tree")),
        KeyBinding::new("cmd-enter", FinishEdit, typing),
        KeyBinding::new("escape", CancelEdit, typing),
        KeyBinding::new("up", SelectPrevious, choosing),
        KeyBinding::new("down", SelectNext, choosing),
        KeyBinding::new("enter", FinishEdit, choosing),
        KeyBinding::new("escape", CancelEdit, choosing),
    ];
    rows.chain(others).collect()
}
