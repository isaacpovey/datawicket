use gpui::{KeyBinding, actions};

actions!(
    complete,
    [
        ShowSuggestions,
        NextSuggestion,
        PreviousSuggestion,
        AcceptSuggestion,
        CloseSuggestions,
    ]
);

/// Around an editor that has suggestions.
pub const CONTEXT: &str = "Completion";
pub const CONTEXT_WITH_LIST: &str = "Completion Suggesting";

/// They win from the editor's own because they are bound later.
pub fn shortcuts() -> Vec<KeyBinding> {
    let list = Some("Suggesting > Input");
    vec![
        KeyBinding::new("ctrl-space", ShowSuggestions, Some("Completion > Input")),
        KeyBinding::new("down", NextSuggestion, list),
        KeyBinding::new("up", PreviousSuggestion, list),
        KeyBinding::new("enter", AcceptSuggestion, list),
        KeyBinding::new("tab", AcceptSuggestion, list),
        KeyBinding::new("escape", CloseSuggestions, list),
    ]
}
