use datawicket_core::{engine::Column, value::Value};
use datawicket_ui::{ActiveTokens, Tokens, code_text};
use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, ParentElement, Styled, Window, div, list, px,
};

use super::{
    Grid,
    json::{pretty, write_json},
    table::{Look, value_look},
    text::{Cut, write_text},
};

/// Laying out more than this would hold up the window. Copying the cell gives all of it.
const VALUE_CHARACTERS: usize = 10_000;

impl Grid {
    /// Every value of the row with the keyboard under its column's name, with JSON spread over
    /// lines. Builds only the values on screen, because a row can have hundreds of long ones.
    pub fn details(&self, cx: &App) -> Option<AnyElement> {
        let rows = self.rows(cx);
        let row = rows.selection?.head().row;
        let fields = rows.rows.get(row)?.len().min(rows.columns.len());
        if self.details_row.replace(Some(row)) != Some(row) {
            self.details.remeasure();
        }
        if self.details.item_count() != fields {
            self.details.reset(fields);
        }
        let table = self.table.clone();
        let show = move |position: usize, _: &mut Window, cx: &mut App| {
            let rows = table.read(cx).delegate();
            let column = rows.columns.get(position);
            let value = rows.rows.get(row).and_then(|row| row.get(position));
            let shown = column.zip(value);
            div()
                .children(shown.map(|(column, value)| field(column, value, cx.tokens())))
                .into_any_element()
        };
        let details = list(self.details.clone(), show);
        Some(
            details
                .size_full()
                .px(px(16.))
                .py(px(12.))
                .into_any_element(),
        )
    }
}

fn field(column: &Column, value: &Value, tokens: &Tokens) -> Div {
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
                        .child(column.name.clone()),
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
