use datawicket_ui::{
    ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, FocusRing, Icon, IconName, Tokens,
};
use gpui::{
    Action, App, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
};

use super::title_bar;
use crate::actions::{
    SearchOrJump, ShowApprovals, ShowHistory, ShowSavedQueries, ShowSettings, shortcut_of,
};

#[derive(IntoElement)]
pub struct Sidebar {
    /// Rows act on what the shell handles, whatever has the keyboard now.
    pub shell: FocusHandle,
}

impl RenderOnce for Sidebar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let row = |icon, label, action: Box<dyn Action>| SidebarRow {
            icon,
            label,
            action,
            shell: self.shell.clone(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.sidebar)
            .child(title_bar::drag_area().h(title_bar::HEIGHT))
            .child(rows([
                row(
                    IconName::Search,
                    "Search or jump to",
                    Box::new(SearchOrJump),
                ),
                row(IconName::Inbox, "Approvals", Box::new(ShowApprovals)),
                row(IconName::Clock, "History", Box::new(ShowHistory)),
                row(
                    IconName::Bookmark,
                    "Saved queries",
                    Box::new(ShowSavedQueries),
                ),
            ]))
            .child(no_connections(tokens))
            .child(
                rows([row(IconName::Settings, "Settings", Box::new(ShowSettings))])
                    .py(px(8.))
                    .border_t_1()
                    .border_color(tokens.line),
            )
    }
}

fn no_connections(tokens: &Tokens) -> Div {
    div()
        .flex_1()
        .px(px(16.))
        .text_color(tokens.dim)
        .child(
            div()
                .pt(px(18.))
                .pb(px(6.))
                .text_size(px(12.))
                .child("Connections"),
        )
        .child("None yet")
}

fn rows(rows: impl IntoIterator<Item = SidebarRow>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.))
        .px(px(8.))
        .children(rows)
}

/// Runs an action. Faded while nothing handles it.
#[derive(IntoElement)]
struct SidebarRow {
    icon: IconName,
    label: &'static str,
    action: Box<dyn Action>,
    shell: FocusHandle,
}

impl RenderOnce for SidebarRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let shortcut = shortcut_of(self.action.as_ref(), window);
        let is_available = window.is_action_available_in(self.action.as_ref(), &self.shell, cx);
        let row = div()
            .id(self.label)
            .role(Role::Button)
            .aria_label(self.label)
            .h(CONTROL_HEIGHT)
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(CONTROL_RADIUS)
            .text_color(tokens.muted)
            .child(Icon::from(self.icon))
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .when_some(shortcut, |row, shortcut| {
                row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens.dim)
                        .child(shortcut),
                )
            });
        if is_available {
            row.focus_ring(tokens)
                .hover(|style| style.bg(tokens.hover))
                .on_click(move |_, window, cx| {
                    window.dispatch_action(self.action.boxed_clone(), cx);
                })
        } else {
            row.opacity(0.5)
        }
    }
}
