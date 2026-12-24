use std::time::Duration;

use gpui::SharedString;
use gpui_component::input::{Rope, RopeExt};
use time::OffsetDateTime;

const TITLE_LINES: usize = 20;
const TITLE_CHARACTERS: usize = 40;

/// The first line that says something, without its comment mark.
pub fn title_of(text: &Rope) -> SharedString {
    let line = text
        .iter_lines()
        .take(TITLE_LINES)
        .map(|line| {
            let start: String = line.chars().take(TITLE_CHARACTERS * 2).collect();
            start
                .trim_matches(|character: char| {
                    character.is_whitespace() || matches!(character, '-' | '/' | '*' | ';')
                })
                .to_owned()
        })
        .find(|line| !line.is_empty());
    match line {
        None => "New query".into(),
        Some(line) if line.chars().count() > TITLE_CHARACTERS => {
            let start: String = line.chars().take(TITLE_CHARACTERS).collect();
            format!("{}…", start.trim_end()).into()
        }
        Some(line) => line.into(),
    }
}

/// Counted things, such as "1 row" or "1,000 rows".
pub fn count(number: u64, thing: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{} {thing}{plural}", grouped(number))
}

pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let first = digits.len() % 3;
    digits
        .char_indices()
        .flat_map(|(position, digit)| {
            let starts_group = position > 0 && position % 3 == first;
            starts_group.then_some(',').into_iter().chain([digit])
        })
        .collect()
}

/// Two digits that count, such as `2.1k`, `84k` or `4.8M`.
pub fn short_count(number: u64) -> String {
    shortened(number, ["", "k", "M", "B", "T"])
}

/// Such as `412 MB`. In thousands, as macOS counts them.
pub fn size(bytes: u64) -> String {
    shortened(bytes, [" B", " kB", " MB", " GB", " TB"])
}

/// The units are a thousand times as large as the ones before.
fn shortened(number: u64, units: [&str; 5]) -> String {
    let sizes = [1, 1_000, 1_000_000, 1_000_000_000, 1_000_000_000_000];
    let position = sizes.iter().rposition(|size| number >= *size).unwrap_or(0);
    let (size, unit) = (sizes[position], units[position]);
    match (number / size, number % size * 10 / size) {
        (whole @ 0..10, tenths @ 1..) => format!("{whole}.{tenths}{unit}"),
        (whole, _) => format!("{whole}{unit}"),
    }
}

pub fn time_taken(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0 => format!("{} ms", time.as_millis()),
        1..=59 => format!("{:.1} s", time.as_secs_f64()),
        60..=3599 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

pub fn time_ago(time: Duration) -> String {
    match time.as_secs() {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", time.as_secs() / 60),
        seconds @ 3600..=86_399 => format!("{} h ago", seconds / 3600),
        86_400..=172_799 => "1 day ago".to_owned(),
        seconds => format!("{} days ago", seconds / 86_400),
    }
}

/// As [`time_ago`]. The clock may have been set back since.
pub fn time_since(moment: OffsetDateTime) -> String {
    let ago = OffsetDateTime::now_utc() - moment;
    time_ago(ago.try_into().unwrap_or_default())
}

/// A query as a name in a list.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_first_words_in_the_text() {
        for (text, expected) in [
            ("", "New query"),
            ("\n  \n;\n", "New query"),
            ("-- Revenue by country\nselect 1", "Revenue by country"),
            ("/* Revenue */\nselect 1", "Revenue"),
            ("\n\nselect 1;", "select 1"),
            (
                "select a, b, c, d, e, f, g, h, i, j, k, l, m, n",
                "select a, b, c, d, e, f, g, h, i, j, k,…",
            ),
        ] {
            assert_eq!(title_of(&Rope::from(text)), expected);
        }
    }

    #[test]
    fn numbers_are_grouped_in_thousands() {
        for (number, expected) in [
            (0, "0 rows"),
            (1, "1 row"),
            (999, "999 rows"),
            (1_000, "1,000 rows"),
            (12_345_678, "12,345,678 rows"),
        ] {
            assert_eq!(count(number, "row"), expected);
        }
    }

    #[test]
    fn large_numbers_are_short() {
        for (number, expected) in [
            (0, "0"),
            (36, "36"),
            (999, "999"),
            (1_000, "1k"),
            (2_149, "2.1k"),
            (9_999, "9.9k"),
            (84_321, "84k"),
            (999_999, "999k"),
            (1_200_000, "1.2M"),
            (4_800_000_000, "4.8B"),
            (u64::MAX, "18446744T"),
        ] {
            assert_eq!(short_count(number), expected);
        }
        for (bytes, expected) in [(0, "0 B"), (8_192, "8.1 kB"), (412_000_000, "412 MB")] {
            assert_eq!(size(bytes), expected);
        }
    }

    #[test]
    fn times_get_the_unit_that_reads_best() {
        for (milliseconds, expected) in [
            (0, "0 ms"),
            (999, "999 ms"),
            (1_240, "1.2 s"),
            (61_000, "1 min 1 s"),
            (7_260_000, "2 h 1 min"),
        ] {
            assert_eq!(time_taken(Duration::from_millis(milliseconds)), expected);
        }
        assert_eq!(time_ago(Duration::from_secs(5)), "just now");
        assert_eq!(time_ago(Duration::from_secs(130)), "2 min ago");
        assert_eq!(time_ago(Duration::from_secs(7_300)), "2 h ago");
        assert_eq!(time_ago(Duration::from_hours(25)), "1 day ago");
        assert_eq!(time_ago(Duration::from_hours(24 * 9)), "9 days ago");
    }

    #[test]
    fn a_query_in_a_list_is_one_line() {
        assert_eq!(
            one_line("  select *\n\tfrom orders\n"),
            "select * from orders"
        );
    }
}
