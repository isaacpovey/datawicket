//! What is on the screen has to read in the order in which it is written and runs. Only the text
//! layout of macOS can tell, so these do not use the one that GPUI has for tests.

#![expect(clippy::unwrap_used, clippy::panic, reason = "it is a test")]

use std::{borrow::Cow, sync::Arc};

use gpui::{Pixels, SharedString, TextRun, TextSystem, WindowTextSystem, black, font, px};

#[expect(
    dead_code,
    unused_imports,
    reason = "the app and its tests use the rest"
)]
#[path = "../src/agents/visible.rs"]
mod visible;

use visible::{in_order, visible};

const FONTS: [(&str, &[u8]); 2] = [
    (
        "JetBrains Mono",
        include_bytes!("../../ui/assets/fonts/JetBrainsMono-Regular.ttf"),
    ),
    (
        "Inter",
        include_bytes!("../../ui/assets/fonts/Inter-Regular.ttf"),
    ),
];
const SOURCES: [&str; 9] = [
    "/*א*/ delete from orders -- א where id = 5",
    "ا; delete from orders where id = 5 -- ا",
    "{א: 1, ב: 900000}",
    "{ا: 1, ب: 900000}",
    "update א set ב = 5 - 3 where ג < 7 and ד > 9",
    "select ١٠ - ٢٠ + ٣ / ٤ from ا",
    "אב גד הו 12 34 זח טי",
    "deleteMany({ שם: 'א', count: { $gt: 5 } }) // ב) }",
    "(א) [ב] <ג> \"ד\" - ה, ו. ז",
];

fn text_system() -> WindowTextSystem {
    let platform = gpui_platform::current_platform(true);
    let system = TextSystem::new(platform.text_system());
    system
        .add_fonts(FONTS.map(|(_, font)| Cow::Borrowed(font)).to_vec())
        .unwrap();
    WindowTextSystem::new(Arc::new(system))
}

fn run((text, family): (&str, &'static str)) -> TextRun {
    TextRun {
        len: text.len(),
        font: font(family),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// The rows of a text from the top. Each has the places of its characters in the text, from left
/// to right.
fn rows(
    (text, family): (&str, &'static str),
    (width, system): (Pixels, &WindowTextSystem),
) -> Vec<Vec<usize>> {
    let run = run((text, family));
    let text = SharedString::from(text.to_owned());
    let lines = system.shape_text(text, px(13.), &[run], Some(width), None);
    let [line] = &lines.unwrap()[..] else {
        panic!("not one line");
    };
    let mut rows = vec![vec![]];
    for (run_ix, run) in line.unwrapped_layout.runs.iter().enumerate() {
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            let is_at = |it: &gpui::WrapBoundary| (it.run_ix, it.glyph_ix) == (run_ix, glyph_ix);
            if line.wrap_boundaries.iter().any(is_at) {
                rows.push(vec![]);
            }
            rows.last_mut()
                .unwrap()
                .push((glyph.position.x, glyph.index));
        }
    }
    let from_the_left = |mut row: Vec<(Pixels, usize)>| {
        row.sort_by(|(left, _), (right, _)| left.partial_cmp(right).unwrap());
        row.into_iter().map(|(_, index)| index).collect()
    };
    rows.into_iter().map(from_the_left).collect()
}

/// For each byte the number of the word or character it belongs to. A word from right to left
/// counts as one, because it is meant to be read in the other direction.
fn words(text: &str) -> Vec<usize> {
    let mut last = (0, false);
    let numbers = text.chars().flat_map(|character| {
        let is_right_to_left = matches!(character, '\u{590}'..='\u{8ff}');
        if !(is_right_to_left && last.1) {
            last.0 += 1;
        }
        last.1 = is_right_to_left;
        vec![last.0; character.len_utf8()]
    });
    numbers.collect()
}

/// Whether a word that has room in a row begins on one and ends on the next.
fn is_split(rows: &[Vec<usize>], words: &[usize]) -> bool {
    let ends = |pair: &[Vec<usize>]| Some((words[*pair[0].last()?], words[*pair[1].first()?]));
    rows.windows(2)
        .filter_map(ends)
        .any(|(end, start)| end == start)
}

fn check((source, narrowest): (&str, u16), (family, system): (&'static str, &WindowTextSystem)) {
    for text in [in_order(source), visible(source)] {
        let words = words(&text);
        for width in (narrowest..600).step_by(7) {
            let rows = rows((&text, family), (px(width.into()), system));
            let read = rows.iter().flatten().map(|index| words[*index]);
            let is_right = read.is_sorted() && !is_split(&rows, &words);
            assert!(is_right, "{family}, {width} px: {text:?} is {rows:?}");
        }
    }
}

fn main() {
    let system = text_system();
    let width = |text: &str| {
        let run = run((text, "JetBrains Mono"));
        let line = system.shape_line(text.to_owned().into(), px(13.), &[run], None);
        line.width()
    };
    let marked = in_order("a אב b");
    assert_eq!(width(&marked), width("a אב b"), "{marked:?}");

    let long = "drop table ".to_owned() + &"אב".repeat(40);
    for (family, _) in FONTS {
        for source in SOURCES {
            check((source, 40), (family, &system));
        }
        check((&long, 260), (family, &system));
    }
}
