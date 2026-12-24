//! What the details panel of the window shows about the selected row.

use datawicket_ui::{ActiveTokens, Button, FocusRing, IconName, code_text};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, transparent_black,
};

use super::{
    DataEvent, DataView, InWindow,
    linked::{Count, Counted},
};
use crate::{actions::ToggleDetails, console::grouped, grid::one_line};

impl DataView {
    pub fn details(&mut self, (window, cx): InWindow<'_, '_>) -> Option<AnyElement> {
        self.follow_selected_row(cx);
        let shown = self.shown.as_ref()?;
        let values = shown.sheet.details(cx)?;
        let tokens = cx.tokens();
        let height = window.viewport_size().height * 0.4;
        let linked = (!self.linked.links.is_empty()).then(|| {
            div()
                .id("linked-rows")
                .flex_none()
                .max_h(height)
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(14.))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(tokens.line)
                .child(
                    div()
                        .px(px(6.))
                        .pb(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Linked rows"),
                )
        });
        let linked = linked.map(|list| {
            let rows = self.linked.links.iter().enumerate();
            list.children(rows.map(|(position, counted)| {
                let link = &counted.link;
                let is_clear = self.linked.is_only_one_to(&link.object);
                let through = (!is_clear).then(|| one_line(&link.through).to_string());
                linked_row((position, counted, through), cx)
            }))
        });
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .children(self.details_title(cx))
                .child(div().flex_1().min_h_0().child(values))
                .children(linked)
                .into_any_element(),
        )
    }

    /// The table, and what tells this row from the others.
    fn details_title(&self, cx: &App) -> Option<Div> {
        let sheet = &self.shown.as_ref()?.sheet;
        let row = sheet.values(sheet.selected(cx)?.row, cx)?;
        let key = self.with_rows(|rows| rows.key_of(row), cx);
        let key: Vec<_> = key
            .into_iter()
            .flatten()
            .map(|(_, value)| crate::grid::cell_text(&value).to_string())
            .collect();
        let name = self.object.path.last().map(|name| one_line(name));
        let title = format!("{} {}", name.unwrap_or_default(), key.join(" "));
        let close = Button::icon_only(IconName::Close, "Hide details")
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleDetails), cx));
        Some(
            div()
                .flex_none()
                .pl(px(16.))
                .pr(px(10.))
                .pt(px(8.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(close),
        )
    }
}

fn linked_row(
    (position, Counted { link, count }, through): (usize, &Counted, Option<String>),
    cx: &Context<DataView>,
) -> AnyElement {
    let tokens = cx.tokens();
    let words = match count {
        Count::Asking => "…".to_owned(),
        Count::Known(count) => grouped(*count),
        Count::Failed => "not known".to_owned(),
    };
    let name = link.object.path.last().map(|name| one_line(name));
    let (object, conditions) = (link.object.clone(), link.conditions.clone());
    let color = match count {
        Count::Known(0) => tokens.dim,
        Count::Asking | Count::Known(_) | Count::Failed => tokens.accent,
    };
    div()
        .id(("linked", position))
        .h(px(28.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .focus_ring(tokens)
        .cursor_pointer()
        .hover(|row| row.bg(tokens.hover))
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(DataEvent::OpenRows(object.clone(), conditions.clone()));
        }))
        .child(
            code_text(name.unwrap_or_default())
                .min_w_0()
                .truncate()
                .text_color(color),
        )
        .child(
            code_text(through.unwrap_or_default())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(tokens.dim),
        )
        .child(div().flex_none().text_color(tokens.muted).child(words))
        .into_any_element()
}
