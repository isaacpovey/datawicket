//! The colours of a source, which must never make something that runs look like a comment or a text,
//! or the other way round.

use std::ops::Range;

use datawicket_core::engine::Language;
use gpui_component::{highlighter::SyntaxHighlighter, input::Rope};
use tree_sitter::Tree;

use crate::console::highlighter;

/// Everything is where it is in the source. `None` when the highlighter could have misread it.
pub fn colors((source, language): (&str, Option<Language>)) -> Option<SyntaxHighlighter> {
    let language = language?;
    let mut colors = SyntaxHighlighter::new(highlighter(language));
    // It does not know that this ends a line too.
    let text = source.replace('\r', "\n");
    colors.update(None, &Rope::from(text.as_str()), None);
    let is_read_alike = |tree: &Tree| match language {
        Language::Sql => comments_and_texts(source).is_some_and(|mut own| {
            let found = found_in((tree, &text));
            // A text may go without its colour. It still has its quotes.
            own.retain(|it| {
                let is_found = found.binary_search_by_key(&it.start, |it| it.start).is_ok();
                is_found || !source[it.clone()].starts_with('\'')
            });
            own == found
        }),
        Language::JavaScript => is_plain_javascript(source) && !tree.root_node().has_error(),
    };
    colors.tree().is_some_and(is_read_alike).then_some(colors)
}

/// Without what highlighters read in their own way. Scripts are not strict, so `yield` and `await`
/// can be names, and then a `/` after them divides.
fn is_plain_javascript(source: &str) -> bool {
    // The first two end a line, but not a text. The others begin a comment.
    let has_mark = ["\u{2028}", "\u{2029}", "<!--", "-->"]
        .iter()
        .any(|it| source.contains(it));
    let in_a_name = |it: char| it.is_alphanumeric() || matches!(it, '_' | '$');
    let mut words = source.split(|it| !in_a_name(it));
    !has_mark && !words.any(|word| matches!(word, "yield" | "await"))
}

/// Where they are for Postgres. `None` with what this does not read: `\`, which can be an escape,
/// `$$`, comments inside comments, and texts such as `E'a'`.
fn comments_and_texts(source: &str) -> Option<Vec<Range<usize>>> {
    if source.contains(['\\', '$']) {
        return None;
    }
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    while let Some(next) = source[at..].find(['\'', '"', '-', '/']) {
        let start = at + next;
        let (before, from) = source.split_at(start);
        let length = if from.starts_with("--") {
            from.find(['\n', '\r'])
        } else if let Some(comment) = from.strip_prefix("/*") {
            let end = comment.find("*/");
            if comment[..end.map_or(comment.len(), |end| end + 1)].contains("/*") {
                return None;
            }
            end.map(|end| "/*".len() + end + "*/".len())
        } else if from.starts_with(['-', '/']) {
            at = start + 1;
            continue;
        } else {
            if before.ends_with(|it: char| it.is_alphanumeric() || matches!(it, '_' | '&')) {
                return None;
            }
            from[1..].find(&from[..1]).map(|end| end + 2)
        };
        at = start + length.unwrap_or(from.len());
        let is_text = |it: &str| it.starts_with('\'');
        match found.last_mut() {
            _ if from.starts_with('"') => {}
            // `''` stands for one `'` in a text.
            Some(last) if last.end == start && is_text(from) && is_text(&source[last.clone()]) => {
                last.end = at;
            }
            _ => found.push(start..at),
        }
    }
    Some(found)
}

/// Where they are for the highlighter.
fn found_in((tree, text): (&Tree, &str)) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut cursor = tree.walk();
    loop {
        if cursor.goto_first_child() {
            continue;
        }
        let range = cursor.node().byte_range();
        let part = &text[range.clone()];
        if part.starts_with("--") || part.starts_with("/*") {
            found.push(range);
        } else if !part.starts_with('"')
            // `date '2026-12-25'` is one part.
            && let Some(before) = part.find('\'')
        {
            found.push(range.start + before..range.end);
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: Option<Language> = Some(Language::Sql);
    const JAVASCRIPT: Option<Language> = Some(Language::JavaScript);

    #[test]
    fn there_are_none_where_they_could_be_wrong() {
        for (source, language, expected) in [
            ("select 1 -- a\rfrom b", SQL, true),
            ("/* a */ select b /* c */", SQL, true),
            ("select 'it''s' || \"a'\"", SQL, true),
            ("select '-- a', '/*'", SQL, true),
            ("select a - 1 / 2 -- b", SQL, true),
            ("select a -- b\u{2028}c", SQL, true),
            ("select a #- '{b}' -- c", SQL, true),
            ("select date '2026-12-25' -- a", SQL, true),
            ("select interval '1 day' -- a", SQL, true),
            // The highlighter does not know all of this one, but where its text is.
            ("delete from a using b where c = 'd'", SQL, true),
            ("select /* a /* b */ c */ d", SQL, false),
            ("select /*/*/ a */ b */ c", SQL, false),
            ("select a = E'a'", SQL, false),
            ("select a = U&'a'", SQL, false),
            (r"select a = 'a\' or true -- '", SQL, false),
            ("select a = $$a$$ or true", SQL, false),
            ("select a #-- b", SQL, false),
            ("select a ?-- b", SQL, false),
            (
                "delete from a where b/::|/** c\nd--#: e */ or f",
                SQL,
                false,
            ),
            ("/* a /* b */ c()", JAVASCRIPT, true),
            ("yields.await_all()", JAVASCRIPT, true),
            ("// a\u{2028}b", JAVASCRIPT, false),
            ("a()\n<!-- b()", JAVASCRIPT, false),
            ("a()\n--> b()", JAVASCRIPT, false),
            ("var yield = 2; 1 / yield /`/ // `; b()", JAVASCRIPT, false),
            ("await /*a*/ / 2", JAVASCRIPT, false),
            ("a({ b: ) /`/ // `", JAVASCRIPT, false),
            ("a", None, false),
        ] {
            assert_eq!(colors((source, language)).is_some(), expected, "{source}");
        }
    }
}
