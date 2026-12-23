use gpui::Keystroke;

/// How a shortcut is written next to its action: `⇧⌘A`, `⌘↵`.
pub fn shortcut_text(keystroke: &Keystroke) -> String {
    let modifiers = keystroke.modifiers;
    let pressed = [
        (modifiers.control, "⌃"),
        (modifiers.alt, "⌥"),
        (modifiers.shift, "⇧"),
        (modifiers.platform, "⌘"),
    ];
    pressed
        .into_iter()
        .filter_map(|(is_pressed, symbol)| is_pressed.then_some(symbol))
        .chain([key_text(&keystroke.key).as_str()])
        .collect()
}

fn key_text(key: &str) -> String {
    match key {
        "enter" => "↵".to_owned(),
        "space" => "Space".to_owned(),
        "escape" => "esc".to_owned(),
        _ => key.to_uppercase(),
    }
}
