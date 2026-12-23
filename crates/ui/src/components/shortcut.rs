use gpui::Keystroke;
use gpui_component::kbd::Kbd;

/// How a shortcut is written next to its action: `⇧⌘A`, `⌘↵`.
pub fn shortcut_text(keystroke: &Keystroke) -> String {
    Kbd::format(keystroke).replace('⏎', "↵").replace('⎋', "esc")
}
