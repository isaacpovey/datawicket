/// What there is to say about a table, a column or a function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    /// Such as the type of a column.
    pub kind: String,
    pub parts: Vec<Part>,
}

/// Words, code, or words with code under them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Part {
    pub words: String,
    pub code: String,
}

/// The database holds this text, and laying out a lot of it would hold up the window.
const LONGEST_TEXT: usize = 300;
const MOST_LISTED: usize = 20;

impl Part {
    pub fn words(words: &str) -> Self {
        Self {
            words: shortened(words),
            ..Self::default()
        }
    }

    pub fn code(code: &str) -> Self {
        Self {
            code: shortened(code),
            ..Self::default()
        }
    }
}

fn shortened(text: &str) -> String {
    match text.char_indices().nth(LONGEST_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// With commas, and only the first of many.
pub fn listed<'a>(names: impl ExactSizeIterator<Item = &'a str>) -> String {
    let more = names.len().saturating_sub(MOST_LISTED);
    let shown: Vec<_> = names.take(MOST_LISTED).map(shortened).collect();
    match more {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}
