use gpui::{
    AnyElement, App, ClickEvent, Div, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement,
    Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
};
use gpui_component::{Selectable, menu::DropdownMenu};

use super::{ClickHandler, Selection};
use crate::{
    focus::FocusRing,
    icon::{Icon, IconName},
    tokens::{ActiveTokens, FIELD_HEIGHT, FIELD_RADIUS},
};

/// Shows the current choice and opens a list of others, with [`DropdownMenu`].
#[derive(IntoElement)]
pub struct PickerChip {
    base: Stateful<Div>,
    /// Says what is being picked, such as "Schema".
    label: SharedString,
    value: AnyElement,
    size: Size,
    menu: Selection,
    on_click: Option<ClickHandler>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    /// As wide as what is picked.
    Chip,
    /// As tall as a text field, and as wide as there is room.
    Field,
}

impl PickerChip {
    pub fn new(label: impl Into<SharedString>, value: impl IntoElement) -> Self {
        let label = label.into();
        Self {
            base: div().id(label.clone()),
            label,
            value: value.into_any_element(),
            size: Size::Chip,
            menu: Selection::Unselected,
            on_click: None,
        }
    }

    /// Fits in a form, between text fields.
    pub fn as_field(self) -> Self {
        Self {
            size: Size::Field,
            ..self
        }
    }

    pub fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Box::new(handler)),
            ..self
        }
    }
}

impl InteractiveElement for PickerChip {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Styled for PickerChip {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

/// Selected while its menu is open.
impl Selectable for PickerChip {
    fn selected(self, is_open: bool) -> Self {
        Self {
            menu: is_open.into(),
            ..self
        }
    }

    fn is_selected(&self) -> bool {
        self.menu == Selection::Selected
    }
}

impl DropdownMenu for PickerChip {}

impl RenderOnce for PickerChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let fill = match (self.menu, self.size) {
            (Selection::Selected, _) => tokens.selected,
            (Selection::Unselected, Size::Chip) => tokens.raised,
            (Selection::Unselected, Size::Field) => tokens.background,
        };
        let base = match self.size {
            Size::Chip => self
                .base
                .h(px(24.))
                .px(px(8.))
                .rounded(px(5.))
                .text_size(px(12.5)),
            Size::Field => self
                .base
                .h(FIELD_HEIGHT)
                .w_full()
                .px(px(10.))
                .justify_between()
                .rounded(FIELD_RADIUS),
        };
        base.role(Role::ComboBox)
            .aria_label(self.label)
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .border_1()
            .border_color(tokens.strong_line)
            .bg(fill)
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
