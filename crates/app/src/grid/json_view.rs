use std::ops::Range;

use datawicket_core::value::Value;
use datawicket_ui::{ActiveTokens, Tokens, code_text};
use gpui::{
    App, Context, Div, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Stateful, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use super::{
    Grid,
    json::write_json,
    selection::{CellAt, GridSize, Selection, Span},
    text::{Cut, LINE_CHARACTERS},
};

/// One line of the rows written as JSON. Worked out from its position, so that only the lines
/// on screen are ever written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    ListStart,
    RowStart(usize),
    Field(CellAt),
    RowEnd(usize),
    ListEnd,
}

fn line_count(size: GridSize) -> usize {
    size.rows * lines_for_a_row(size) + 2
}

/// One for each column and one for each brace.
fn lines_for_a_row(size: GridSize) -> usize {
    size.columns + 2
}

fn line_at(position: usize, size: GridSize) -> Line {
    let Some(position) = position.checked_sub(1) else {
        return Line::ListStart;
    };
    let row = position / lines_for_a_row(size);
    let within = position % lines_for_a_row(size);
    match within.checked_sub(1) {
        _ if row >= size.rows => Line::ListEnd,
        None => Line::RowStart(row),
        Some(column) if column < size.columns => Line::Field(CellAt { row, column }),
        Some(_) => Line::RowEnd(row),
    }
}

pub fn line_of(cell: CellAt, size: GridSize) -> usize {
    1 + cell.row * lines_for_a_row(size) + 1 + cell.column
}

impl Grid {
    pub(super) fn json_lines(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = line_count(self.rows(cx).size());
        let lines = cx.processor(|grid, visible: Range<usize>, _, cx| {
            visible
                .map(|position| grid.json_line(position, cx))
                .collect::<Vec<_>>()
        });
        div()
            .id("json")
            .size_full()
            .py(px(8.))
            .track_focus(&self.json_focus)
            .child(
                uniform_list("json-lines", count, lines)
                    .size_full()
                    .track_scroll(&self.json_scroll),
            )
    }

    fn json_line(&self, position: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tokens = cx.tokens();
        let rows = self.rows(cx);
        let size = rows.size();
        let brace = |indent: f32, text: &'static str| {
            code_text(text).pl(px(indent)).text_color(tokens.muted)
        };
        let line = match line_at(position, size) {
            Line::ListStart => brace(16., "["),
            Line::ListEnd => brace(16., "]"),
            Line::RowStart(_) => brace(32., "{"),
            Line::RowEnd(row) => {
                let is_last = row + 1 == size.rows;
                brace(32., if is_last { "}" } else { "}," })
            }
            Line::Field(cell) => {
                let value = rows.rows[cell.row].get(cell.column).unwrap_or(&Value::Null);
                field(&self.json_keys[cell.column], value, tokens)
                    .children((cell.column + 1 < size.columns).then_some(","))
                    .when(rows.is_selected(cell), |line| {
                        line.bg(tokens.accent_background)
                    })
                    .on_mouse_down(MouseButton::Left, self.select_on_press(cell, cx))
            }
        };
        line.h(px(22.)).line_height(px(22.)).pr(px(16.)).truncate()
    }

    fn select_on_press(
        &self,
        cell: CellAt,
        cx: &Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |grid, event: &MouseDownEvent, _, cx| {
            grid.table.update(cx, |table, cx| {
                let selection = &mut table.delegate_mut().selection;
                *selection = Some(match *selection {
                    Some(selection) if event.modifiers.shift => selection.extended_to(cell),
                    Some(_) | None => Selection::new(Span::Cells, cell),
                });
                cx.notify();
            });
            cx.notify();
        })
    }
}

fn field(key: &str, value: &Value, tokens: &Tokens) -> Div {
    let mut text = Cut::at(LINE_CHARACTERS);
    // It only fails when it is full.
    write_json(&mut text, value).unwrap_or(());
    let more = if text.is_cut { "…" } else { "" };
    let text = text.text.replace(['\n', '\r'], " ") + more;
    code_text(format!("{key}: "))
        .flex()
        .pl(px(48.))
        .child(div().text_color(json_color(value, tokens)).child(text))
}

fn json_color(value: &Value, tokens: &Tokens) -> Hsla {
    match value {
        Value::Null => tokens.dim,
        Value::Bool(_) => tokens.code_keyword,
        Value::Int32(_) | Value::Int64(_) | Value::Double(_) | Value::Decimal(_) => {
            tokens.code_number
        }
        Value::Json(_) | Value::Array(_) | Value::Document(_) => tokens.text,
        Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. } => tokens.code_string,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_the_shape_of_the_json() {
        let size = GridSize {
            rows: 2,
            columns: 2,
        };
        let lines: Vec<_> = (0..line_count(size))
            .map(|position| line_at(position, size))
            .collect();
        let field = |row, column| Line::Field(CellAt { row, column });
        assert_eq!(
            lines,
            [
                Line::ListStart,
                Line::RowStart(0),
                field(0, 0),
                field(0, 1),
                Line::RowEnd(0),
                Line::RowStart(1),
                field(1, 0),
                field(1, 1),
                Line::RowEnd(1),
                Line::ListEnd,
            ]
        );
        let cell = CellAt { row: 1, column: 1 };
        assert_eq!(line_at(line_of(cell, size), size), Line::Field(cell));
    }

    #[test]
    fn no_rows_are_an_empty_list() {
        let size = GridSize {
            rows: 0,
            columns: 3,
        };
        assert_eq!(line_count(size), 2);
        assert_eq!(line_at(0, size), Line::ListStart);
        assert_eq!(line_at(1, size), Line::ListEnd);
    }
}
