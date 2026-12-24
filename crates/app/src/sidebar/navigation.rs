use datawicket_ui::{ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, FocusRing, Icon, IconName};
use gpui::{
    Action, App, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
};

use crate::actions::{
    SearchOrJump, ShowApprovals, ShowHistory, ShowSavedQueries, ShowSettings, shortcut_of,
};

/// What is above the connections.
pub fn top(shell: &FocusHandle) -> Div {
    rows([
        SidebarRow::new((IconName::Search, "Search or jump to"), SearchOrJump, shell),
        SidebarRow::new((IconName::Inbox, "Approvals"), ShowApprovals, shell),
        SidebarRow::new((IconName::Clock, "History"), ShowHistory, shell),
        SidebarRow::new(
            (IconName::Bookmark, "Saved queries"),
            ShowSavedQueries,
            shell,
        ),
    ])
}

/// What is below them.
pub fn bottom(shell: &FocusHandle) -> Div {
    rows([SidebarRow::new(
        (IconName::Settings, "Settings"),
        ShowSettings,
        shell,
    )])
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
    /// Rows act on what the shell handles, whatever has the keyboard now.
    shell: FocusHandle,
}

impl SidebarRow {
    fn new(
        (icon, label): (IconName, &'static str),
        action: impl Action,
        shell: &FocusHandle,
    ) -> Self {
        Self {
            icon,
            label,
            action: Box::new(action),
            shell: shell.clone(),
        }
    }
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
