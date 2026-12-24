use datawicket_core::engine::Language;
use gpui::KeyBinding;

use crate::search_list::{Leave, OpenSelected, SelectNext, SelectPrevious};

/// Set by the list alone, because Return also presses the buttons above it.
pub const LIST: &str = "StructureList";

/// The box to search in has the same keys, from [`crate::search_list::shortcuts`].
pub fn shortcuts() -> Vec<KeyBinding> {
    let in_the_list = Some(LIST);
    vec![
        KeyBinding::new("up", SelectPrevious, in_the_list),
        KeyBinding::new("down", SelectNext, in_the_list),
        KeyBinding::new("enter", OpenSelected, in_the_list),
        KeyBinding::new("escape", Leave, in_the_list),
    ]
}

/// The name of a grammar in the editor.
pub fn highlighting(language: Language) -> &'static str {
    match language {
        Language::Sql => "sql",
        Language::JavaScript => "javascript",
    }
}
