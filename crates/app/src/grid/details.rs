use std::cell::Cell;

use datawicket_core::{
    engine::Column,
    text::{write_json, write_text},
    value::Value,
};
use datawicket_ui::{ActiveTokens, Tokens, code_text};
use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, ListAlignment, ListState, ParentElement, Styled,
    Window, div, list, px,
};

use super::{
    Grid,
    json::pretty,
    table::{Look, value_look},
    text::{Cut, one_line},
};

/// Laying out more than this would hold up the window. Copying the cell gives all of it.
const VALUE_CHARACTERS: usize = 10_000;

/// The values of one row or document under each other.
pub struct Details {
    pub(super) list: ListState,
    /// The row the list was measured for.
    row: Cell<Option<usize>>,
}

impl Default for Details {
    fn default() -> Self {
        Self {
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            row: Cell::new(None),
        }
    }
}

impl Details {
    /// Builds only the values on screen, because there can be hundreds of long ones.
    pub fn show(
        &self,
        (row, fields): (usize, usize),
        field: impl Fn(usize, &App) -> Option<Div> + 'static,
    ) -> AnyElement {
        if self.row.replace(Some(row)) != Some(row) {
            self.list.remeasure();
        }
        if self.list.item_count() != fields {
            self.list.reset(fields);
        }
        let show = move |position: usize, _: &mut Window, cx: &mut App| {
            div().children(field(position, cx)).into_any_element()
        };
        list(self.list.clone(), show)
            .size_full()
            .px(px(16.))
            .py(px(12.))
            .into_any_element()
    }
}

impl Grid {
    /// Every value of the row with the keyboard under its column's name.
    pub fn details(&self, cx: &App) -> Option<AnyElement> {
        let rows = self.rows(cx);
        let row = rows.selection?.head().row;
        let fields = rows.rows.get(row)?.len().min(rows.columns.len());
        let table = self.table.clone();
        Some(self.details.show((row, fields), move |position, cx| {
            let rows = table.read(cx).delegate();
            let column = rows.columns.get(position)?;
            let value = rows.rows.get(row)?.get(position)?;
            Some(field(column, value, cx.tokens()))
        }))
    }
}

/// With JSON spread over lines.
pub fn field(column: &Column, value: &Value, tokens: &Tokens) -> Div {
    let full = full_value(value);
    let shown = code_text(full.text).line_height(px(20.)).w_full();
    let shown = match value_look(value) {
        Look::Null => shown.italic().text_color(tokens.dim),
        Look::Plain => shown,
    };
    div()
        .flex()
        .flex_col()
        .pb(px(14.))
        .gap(px(2.))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(one_line(&column.name)),
                )
                .child(
                    code_text(column.type_name.clone())
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(tokens.dim),
                ),
        )
        .child(shown)
        .children(full.is_cut.then(|| {
            div()
                .text_size(px(12.))
                .text_color(tokens.dim)
                .child("There is more. Copy the cell to get all of it.")
        }))
}

fn full_value(value: &Value) -> Cut {
    match value {
        Value::Json(json) => pretty(json, VALUE_CHARACTERS),
        Value::Array(_) | Value::Document(_) => {
            let mut json = Cut::at(VALUE_CHARACTERS);
            // It only fails when it is full.
            write_json(&mut json, value).unwrap_or(());
            let mut spread = pretty(&json.text, VALUE_CHARACTERS);
            spread.is_cut |= json.is_cut;
            spread
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_)
        | Value::Tagged { .. } => {
            let mut text = Cut::at(VALUE_CHARACTERS);
            // It only fails when it is full.
            write_text(&mut text, value).unwrap_or(());
            text
        }
    }
}
