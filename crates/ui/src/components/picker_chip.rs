use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px,
};

use super::ClickHandler;
use crate::{
    focus::FocusRing,
    icon::{Icon, IconName},
    tokens::ActiveTokens,
};

/// Shows the current choice and opens a list of others.
#[derive(IntoElement)]
pub struct PickerChip {
    id: ElementId,
    /// Says what is being picked, such as "Schema".
    label: SharedString,
    value: AnyElement,
    on_click: Option<ClickHandler>,
}

impl PickerChip {
    pub fn new(label: impl Into<SharedString>, value: impl IntoElement) -> Self {
        let label = label.into();
        Self {
            id: ElementId::Name(label.clone()),
            label,
            value: value.into_any_element(),
            on_click: None,
        }
    }

    pub fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Box::new(handler)),
            ..self
        }
    }
}

impl RenderOnce for PickerChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        div()
            .id(self.id)
            .role(Role::ComboBox)
            .aria_label(self.label)
            .h(px(24.))
            .min_w_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(5.))
            .border_1()
            .border_color(tokens.strong_line)
            .bg(tokens.raised)
            .text_size(px(12.5))
            .hover(|style| style.bg(tokens.selected))
            .focus_ring(tokens)
            .child(self.value)
            .child(
                div()
                    .text_color(tokens.dim)
                    .child(Icon::from(IconName::ChevronDown).size(px(12.))),
            )
            .when_some(self.on_click, |chip, handler| chip.on_click(handler))
    }
}
