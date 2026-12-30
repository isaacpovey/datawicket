use std::ops::RangeInclusive;

use datawicket_core::{
    engine::{Preview, PreviewColumn, PreviewRow},
    value::Value,
};
use datawicket_ui::{ActiveTokens, Tokens, code_text, read_as};
use gpui::{
    App, Div, FontWeight, InteractiveElement, ParentElement, Pixels, SharedString, Stateful,
    StatefulInteractiveElement, Styled, accesskit::Role, div, prelude::FluentBuilder, px, text,
};

use super::titles::several_changes;
use crate::{
    agents::{in_order, quoted_in_full, visible},
    console::grouped,
    data::is_same_field,
    grid::{Alignment, alignment, cell_text, is_no_value},
};

const MOST_ROWS: usize = 4;
const MOST_COLUMNS: usize = 30;
const LETTER_WIDTH: Pixels = px(8.);
/// In letters, however short or long what is in a column.
const COLUMN: RangeInclusive<usize> = 9..=20;
const NUMBER_WIDTH: Pixels = px(44.);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Changes,
    Deletes,
    Adds,
    /// Nobody knows yet which of the rows are there already.
    AddsOrChanges,
}

/// Which columns to show, in this order.
#[derive(Debug, PartialEq, Eq)]
struct Chosen {
    columns: Vec<(usize, Fate)>,
    left_out: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Stays,
    /// In at least one of the rows that are shown.
    Changes,
}

/// `None` without rows. `summary` is of the operation.
pub fn kind_of((summary, preview): (&str, &Preview)) -> Option<Kind> {
    let is_several = several_changes(summary).is_some();
    preview.sample.first().map(|row| match &row.after {
        None => Kind::Deletes,
        Some(_) if row.before.is_empty() && is_several => Kind::AddsOrChanges,
        Some(_) if row.before.is_empty() => Kind::Adds,
        Some(_) => Kind::Changes,
    })
}

fn rows(preview: &Preview) -> &[PreviewRow] {
    let shown = preview.sample.len().min(MOST_ROWS);
    &preview.sample[..shown]
}

/// The first column tells rows apart, so it stays in front. Then what changes.
fn choose((kind, preview): (Kind, &Preview)) -> Chosen {
    let fate = |column: usize| {
        let differs = |row: &PreviewRow| {
            let after = row.after.as_ref().and_then(|after| after.get(column));
            !is_same_field(row.before.get(column), after)
        };
        match kind {
            Kind::Changes if rows(preview).iter().any(differs) => Fate::Changes,
            Kind::Changes | Kind::Deletes | Kind::Adds | Kind::AddsOrChanges => Fate::Stays,
        }
    };
    let mut columns: Vec<_> = (0..preview.columns.len())
        .map(|column| (column, fate(column)))
        .collect();
    if let [_, others @ ..] = columns.as_mut_slice() {
        others.sort_by_key(|(_, fate)| *fate == Fate::Stays);
    }
    let left_out = columns.len().saturating_sub(MOST_COLUMNS);
    columns.truncate(MOST_COLUMNS);
    Chosen { columns, left_out }
}

fn title_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Changes => "What will change",
        Kind::Deletes => "What will be deleted",
        Kind::Adds => "What will be added",
        Kind::AddsOrChanges => "What will be added or changed",
    }
}

/// Beside the title.
fn note((shown, left_out): (usize, usize)) -> String {
    let rows = match shown {
        1 => "1 row".to_owned(),
        shown => format!("first {shown} rows"),
    };
    let checked = format!("{rows}, checked without changing anything");
    match u64::try_from(left_out) {
        Ok(0) => checked,
        Ok(left_out) => format!("{checked}. {} more columns", grouped(left_out)),
        Err(_) => checked,
    }
}

/// Where a value is. A screen reader goes from one to the next and hears no heads of columns.
#[derive(Clone, Copy)]
struct Place<'a> {
    row: usize,
    /// As it is named to a screen reader, which is not told what somebody else called it before
    /// what the app says.
    column: &'a str,
    /// When a column has two values.
    time: Option<Time>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Time {
    Now,
    After(Turn),
}

/// What becomes of one value in a column that changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Same,
    Changed,
}

impl Time {
    fn in_words(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::After(Turn::Same) => "after, the same",
            Self::After(Turn::Changed) => "after, changed",
        }
    }
}

impl Place<'_> {
    fn in_words(self, value: Option<&Value>) -> String {
        let time = self.time.map(|time| format!(", {}", time.in_words()));
        let place = format!("Row {}{}", self.row, time.unwrap_or_default());
        let column = self.column;
        match value {
            None => format!("{place}, nothing in {column}"),
            Some(Value::Null) => format!("{place}, no value in {column}"),
            Some(value) => format!("{place}, {column}: {}", shown_value(value)),
        }
    }
}

const NOW: &str = "now";
const AFTER: &str = "after";

/// The rows of a preview, now and afterwards.
pub fn preview_table((kind, preview): (Kind, &Preview), cx: &App) -> Div {
    let tokens = cx.tokens();
    let chosen = choose((kind, preview));
    let shown = rows(preview);
    let nothing_differs = chosen.columns.iter().all(|(_, fate)| *fate == Fate::Stays);
    let remark = match kind {
        Kind::Changes if nothing_differs => Some("These rows stay as they are."),
        Kind::AddsOrChanges => {
            Some("A row that is there already can end up with other values than these.")
        }
        Kind::Changes | Kind::Deletes | Kind::Adds => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(10.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text!(title_of(kind))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(tokens.dim)
                        .child(text!(note((shown.len(), chosen.left_out)))),
                ),
        )
        .child(table((&chosen, preview), tokens))
        .children(remark.map(|remark| div().text_color(tokens.muted).child(text!(remark))))
}

fn table((chosen, preview): (&Chosen, &Preview), tokens: &Tokens) -> Stateful<Div> {
    let widths = chosen
        .columns
        .iter()
        .map(|column| (*column, width((*column, preview))));
    let widths: Vec<_> = widths.collect();
    let head = line(tokens)
        .bg(tokens.raised)
        .text_color(tokens.muted)
        .child(number(None, tokens))
        .children(widths.iter().flat_map(|(column, width)| {
            heads((*column, preview), tokens)
                .into_iter()
                .map(|cell| cell.min_w(*width))
        }));
    let body = rows(preview).iter().enumerate().map(|(index, row)| {
        line(tokens)
            .border_t_1()
            .child(number(Some(index + 1), tokens))
            .children(widths.iter().flat_map(|(column, width)| {
                let name = column_in_words(&preview.columns[column.0], column.1);
                cells((*column, (index + 1, &name), row), tokens)
                    .into_iter()
                    .map(|cell| cell.min_w(*width))
            }))
    });
    div()
        .id("preview")
        .role(Role::Group)
        .aria_label("The rows")
        .w_full()
        .overflow_x_scroll()
        .rounded(px(9.))
        .border_1()
        .border_color(tokens.line)
        .child(
            code_text(div().min_w_full().flex().flex_col())
                .child(head)
                .children(body),
        )
}

/// So that short values are not cut. All rows have to agree on it.
fn width(((column, fate), preview): ((usize, Fate), &Preview)) -> Pixels {
    let letters = |text: &str| text.chars().take(*COLUMN.end()).count();
    let values = rows(preview).iter().flat_map(|row| {
        let after = row.after.as_ref().and_then(|after| after.get(column));
        row.before.get(column).into_iter().chain(after)
    });
    let values = values.map(|value| letters(&shown_value(value)));
    let head = &preview.columns[column];
    let head = letters(&head.name) + 1 + letters(&beside_name((head, fate)));
    let longest = values.fold(head, usize::max);
    let longest = longest.clamp(*COLUMN.start(), *COLUMN.end());
    (0..longest).fold(px(24.), |width, _| width + LETTER_WIDTH)
}

fn beside_name((column, fate): (&PreviewColumn, Fate)) -> String {
    match fate {
        Fate::Changes => AFTER.to_owned(),
        Fate::Stays => {
            let type_name = column.types.first().map(|it| visible(&it.name));
            type_name.unwrap_or_default()
        }
    }
}

fn column_in_words(column: &PreviewColumn, fate: Fate) -> String {
    let name = quoted_in_full(&column.name);
    match (fate, beside_name((column, fate))) {
        (Fate::Stays, type_name) if !type_name.is_empty() => format!("{name}, {type_name}"),
        (Fate::Stays | Fate::Changes, _) => name,
    }
}

fn line(tokens: &Tokens) -> Div {
    div()
        .flex()
        .h(px(30.))
        .items_center()
        .border_color(tokens.line)
}

fn number(number: Option<usize>, tokens: &Tokens) -> Div {
    div()
        .w(NUMBER_WIDTH)
        .flex_none()
        .px(px(12.))
        .text_right()
        .text_color(tokens.dim)
        .children(number.map(|number| number.to_string()))
}

fn cell(tokens: &Tokens) -> Div {
    div()
        .flex_1()
        .border_l_1()
        .border_color(tokens.line)
        .h_full()
        .px(px(12.))
        .flex()
        .items_center()
}

fn heads(((column, fate), preview): ((usize, Fate), &Preview), tokens: &Tokens) -> Vec<Div> {
    let mut values = rows(preview)
        .iter()
        .filter_map(|row| row.before.get(column));
    let is_number = values.any(|value| alignment(value) == Some(Alignment::End));
    let column = &preview.columns[column];
    let head = |detail: String| {
        cell(tokens)
            .when(is_number, |cell| cell.justify_end())
            .gap(px(6.))
            .child(div().truncate().child(visible(&column.name)))
            .child(div().flex_none().text_color(tokens.dim).child(detail))
    };
    let last = head(beside_name((column, fate)));
    match fate {
        Fate::Stays => vec![last],
        Fate::Changes => vec![head(NOW.to_owned()), last],
    }
}

fn cells(
    ((column, fate), (number, name), row): ((usize, Fate), (usize, &str), &PreviewRow),
    tokens: &Tokens,
) -> Vec<Stateful<Div>> {
    let before = row.before.get(column);
    let after = row.after.as_ref().and_then(|after| after.get(column));
    let value = |time: Option<Time>, it: Option<&Value>| {
        let place = Place {
            row: number,
            column: name,
            time,
        };
        let it = it.filter(|value| !is_no_value(value));
        let time = time.map(Time::in_words).unwrap_or_default();
        let id = format!("{number} {column} {time}");
        read_as(
            (SharedString::from(id), place.in_words(it)),
            value(it, tokens),
        )
    };
    match fate {
        Fate::Stays => vec![value(None, before.or(after))],
        Fate::Changes => {
            let turn = match is_same_field(before, after) {
                true => Turn::Same,
                false => Turn::Changed,
            };
            let after_that = value(Some(Time::After(turn)), after);
            let after_that = match turn {
                Turn::Same => after_that,
                Turn::Changed => after_that.bg(tokens.green_background),
            };
            vec![value(Some(Time::Now), before), after_that]
        }
    }
}

fn shown_value(value: &Value) -> String {
    in_order(&cell_text(value))
}

fn value(value: Option<&Value>, tokens: &Tokens) -> Div {
    let Some(value) = value else {
        return cell(tokens);
    };
    let is_null = *value == Value::Null;
    let text = div().truncate().child(shown_value(value));
    cell(tokens)
        .when(alignment(value) == Some(Alignment::End), |cell| {
            cell.justify_end()
        })
        .child(match is_null {
            true => text.italic().text_color(tokens.dim),
            false => text,
        })
}

#[cfg(test)]
mod tests {
    use datawicket_core::engine::Matched;

    use super::*;

    fn preview((columns, rows): (usize, Vec<PreviewRow>)) -> Preview {
        let columns = (0..columns).map(|index| PreviewColumn {
            name: format!("c{index}"),
            types: vec![],
        });
        Preview {
            matched: Matched::Unknown,
            columns: columns.collect(),
            sample: rows,
        }
    }

    fn values(values: &[i32]) -> Vec<Value> {
        values.iter().copied().map(Value::Int32).collect()
    }

    fn row(before: &[i32], after: Option<&[i32]>) -> PreviewRow {
        PreviewRow {
            before: values(before),
            after: after.map(values),
        }
    }

    #[test]
    fn what_happens_to_the_rows_is_told_from_them() {
        let added = || row(&[], Some(&[1]));
        for (summary, rows, expected) in [
            ("insert into a", vec![], None),
            ("delete from a", vec![row(&[1], None)], Some(Kind::Deletes)),
            ("insert into a", vec![added()], Some(Kind::Adds)),
            (
                "insert or update in a",
                vec![added()],
                Some(Kind::AddsOrChanges),
            ),
            ("update a", vec![row(&[1], Some(&[1]))], Some(Kind::Changes)),
        ] {
            assert_eq!(kind_of((summary, &preview((1, rows)))), expected);
        }
    }

    #[test]
    fn what_changes_comes_right_after_the_first_column() {
        let rows = vec![
            row(&[1, 2, 3, 4], Some(&[1, 2, 3, 4])),
            row(&[2, 2, 3, 4], Some(&[2, 2, 3, 9])),
        ];
        let chosen = choose((Kind::Changes, &preview((4, rows))));
        let stays = Fate::Stays;
        let expected = [(0, stays), (3, Fate::Changes), (1, stays), (2, stays)];
        assert_eq!(chosen.columns, expected);
        assert_eq!(chosen.left_out, 0);
    }

    #[test]
    fn a_value_is_read_after_where_it_is() {
        let place = |time| Place {
            row: 2,
            column: "“status”",
            time,
        };
        let text = |text: &str| Some(Value::Text(text.into()));
        for (time, value, expected) in [
            (None, text("open"), "Row 2, “status”: open"),
            (Some(Time::Now), text("open"), "Row 2, now, “status”: open"),
            (
                Some(Time::After(Turn::Changed)),
                text("a\u{200b}b"),
                "Row 2, after, changed, “status”: a<U+200B>b",
            ),
            (
                Some(Time::After(Turn::Same)),
                text("open"),
                "Row 2, after, the same, “status”: open",
            ),
            (None, text("null"), "Row 2, “status”: null"),
            (None, Some(Value::Null), "Row 2, no value in “status”"),
            (None, None, "Row 2, nothing in “status”"),
        ] {
            assert_eq!(place(time).in_words(value.as_ref()), expected);
        }
    }

    #[test]
    fn columns_that_are_left_out_are_counted() {
        let many: Vec<i32> = (0..40).collect();
        let rows = vec![row(&many, None)];
        let chosen = choose((Kind::Deletes, &preview((40, rows))));
        assert_eq!((chosen.columns.len(), chosen.left_out), (30, 10));
    }
}
