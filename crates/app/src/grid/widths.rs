use datawicket_core::engine::Column;
use gpui::{Pixels, px};

use super::{Nested, format::Row, text::nested_text};

const ROWS_MEASURED: usize = 100;
/// One character of the 12.5 px code font, which gives every character the same width.
const CODE_CHARACTER: f32 = 7.5;
/// An average character of the interface font at 13 px.
const NAME_CHARACTER: f32 = 7.2;
const TYPE_CHARACTER: f32 = 6.9;
const GAP_BEFORE_TYPE: f32 = 6.;
/// The space beside the text of a cell.
pub const CELL_PADDING: Pixels = px(12.);
/// Both paddings, the line after the cell, and what rounding to whole pixels can take away.
const BESIDE_TEXT: Pixels = px(12. + 12. + 2.);
pub const NARROWEST: Pixels = px(48.);
const WIDEST: Pixels = px(360.);
const NARROWEST_ROW_NUMBERS: Pixels = px(44.);

/// How wide each column has to be for its name and its first rows. Somebody can drag them wider.
pub fn fitted_widths(columns: &[Column], (rows, nested): (&[Row], Nested)) -> Vec<Pixels> {
    let measured = &rows[..rows.len().min(ROWS_MEASURED)];
    columns
        .iter()
        .enumerate()
        .map(|(position, column)| {
            let widest_value = measured
                .iter()
                .filter_map(|row| row.get(position))
                .map(|value| text_width(&nested_text(value, nested), CODE_CHARACTER))
                .fold(px(0.), Pixels::max);
            (header_width(column).max(widest_value) + BESIDE_TEXT).clamp(NARROWEST, WIDEST)
        })
        .collect()
}

/// More rows would not change the widths.
pub fn has_enough_rows(rows: &[Row]) -> bool {
    rows.len() >= ROWS_MEASURED
}

pub fn row_number_width(rows: usize) -> Pixels {
    (text_width(&rows.to_string(), CODE_CHARACTER) + BESIDE_TEXT).max(NARROWEST_ROW_NUMBERS)
}

fn header_width(column: &Column) -> Pixels {
    text_width(&column.name, NAME_CHARACTER)
        + px(GAP_BEFORE_TYPE)
        + text_width(&column.type_name, TYPE_CHARACTER)
}

/// Counts characters instead of laying them out. Being a little off only cuts a value short.
fn text_width(text: &str, character: f32) -> Pixels {
    px(character) * text.chars().count()
}

#[cfg(test)]
mod tests {
    use datawicket_core::value::Value;

    use super::*;

    fn column(name: &str, type_name: &str) -> Column {
        Column {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
        }
    }

    fn rows(texts: &[&str]) -> Vec<Row> {
        texts
            .iter()
            .map(|text| Row::from([Value::Text((*text).to_owned())]))
            .collect()
    }

    #[test]
    fn a_column_fits_its_name_and_values_within_limits() {
        for (name, values, expected) in [
            ("a", vec![], px(66.8)),
            ("a", vec!["x"; 3], px(66.8)),
            (
                "a",
                vec!["short", "twelve chars"],
                px(12. * 7.5) + BESIDE_TEXT,
            ),
            (
                "country_code",
                vec!["AU"],
                px(12. * 7.2 + 6. + 4. * 6.9) + BESIDE_TEXT,
            ),
            ("a", vec!["x".repeat(5000).leak()], WIDEST),
        ] {
            let widths = fitted_widths(&[column(name, "text")], (&rows(&values), Nested::Written));
            let difference = (widths[0] - expected).abs();
            assert!(difference < px(0.5), "{name} {values:?} {widths:?}");
        }
    }

    #[test]
    fn only_the_first_hundred_rows_count() {
        let mut texts = vec!["x"; 100];
        texts.push("much longer than all the others");
        let columns = [column("a", "text")];
        assert_eq!(
            fitted_widths(&columns, (&rows(&texts), Nested::Written)),
            [px(66.8)]
        );
        assert_eq!(
            fitted_widths(&columns, (&rows(&texts), Nested::Written)),
            fitted_widths(&columns, (&rows(&texts[..100]), Nested::Written))
        );
        assert!(has_enough_rows(&rows(&texts)));
        assert!(!has_enough_rows(&rows(&texts[..99])));
    }

    #[test]
    fn row_numbers_get_room_for_the_last_one() {
        assert_eq!(row_number_width(9), NARROWEST_ROW_NUMBERS);
        assert_eq!(row_number_width(100_000), px(71.));
    }
}
