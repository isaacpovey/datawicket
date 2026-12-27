use datawicket_core::connection::Environment;
use gpui::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, accesskit::Role, div,
    prelude::FluentBuilder, px,
};
use gpui_component::tooltip::Tooltip;

use super::{ClickHandler, EnvironmentTag};
use crate::{
    focus::FocusRing,
    icon::{Icon, IconName},
    tokens::{ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, Tokens},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Selected,
    Unselected,
}

impl From<bool> for Selection {
    fn from(is_selected: bool) -> Self {
        if is_selected {
            Self::Selected
        } else {
            Self::Unselected
        }
    }
}

/// One open view in the tab bar. Its environment stays visible when the title is cut short.
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    title: SharedString,
    icon: Icon,
    environment: Option<Environment>,
    selection: Selection,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
    on_close: Option<ClickHandler>,
}

impl Tab {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        icon: impl Into<Icon>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: icon.into().size(px(14.)),
            environment: None,
            selection: Selection::Unselected,
            focus: None,
            on_click: None,
            on_close: None,
        }
    }

    pub fn environment(self, environment: Environment) -> Self {
        Self {
            environment: Some(environment),
            ..self
        }
    }

    pub fn selection(self, selection: Selection) -> Self {
        Self { selection, ..self }
    }

    /// Lets the tab bar notice when the keyboard reaches this tab.
    pub fn focus_handle(self, focus: &FocusHandle) -> Self {
        Self {
            focus: Some(focus.clone()),
            ..self
        }
    }

    pub fn on_close(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_close: Some(Box::new(handler)),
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

impl RenderOnce for Tab {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let full_title = self.title.clone();
        let is_selected = self.selection == Selection::Selected;
        div()
            .id(self.id)
            .group("tab")
            .role(Role::Tab)
            .aria_label(self.title.clone())
            .aria_selected(is_selected)
            .h(CONTROL_HEIGHT)
            .flex_none()
            .min_w(px(64.))
            .max_w(px(240.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(CONTROL_RADIUS)
            .map(|tab| match self.selection {
                Selection::Selected => tab.bg(tokens.selected),
                Selection::Unselected => tab
                    .text_color(tokens.muted)
                    .hover(|style| style.bg(tokens.hover)),
            })
            .focus_ring(tokens)
            .when_some(self.focus, |tab, focus| tab.track_focus(&focus))
            .child(self.icon)
            .child(div().min_w_0().truncate().child(self.title))
            .when_some(self.environment, |tab, environment| {
                tab.child(EnvironmentTag(environment))
            })
            .when_some(self.on_close, |tab, handler| {
                tab.pr(px(6.))
                    .child(close_button((self.selection, handler), tokens))
            })
            .tooltip(move |window, cx| Tooltip::new(full_title.clone()).build(window, cx))
            .when_some(self.on_click, |tab, handler| tab.on_click(handler))
    }
}

fn close_button(
    (selection, handler): (Selection, ClickHandler),
    tokens: &'static Tokens,
) -> impl IntoElement {
    div()
        .id("close")
        .role(Role::Button)
        .aria_label("Close tab")
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(tokens.muted)
        .when(selection == Selection::Unselected, |button| {
            button
                .invisible()
                .group_hover("tab", |style| style.visible())
        })
        .hover(|style| style.bg(tokens.hover).text_color(tokens.text))
        .child(Icon::from(IconName::Close).size(px(12.)))
        .tooltip(|window, cx| Tooltip::new("Close tab").build(window, cx))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            handler(event, window, cx);
        })
}
