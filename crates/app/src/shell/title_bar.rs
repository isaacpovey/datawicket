use datawicket_ui::{ActiveTokens, Button, IconName, Selection, Tab};
use gpui::{
    Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::Shell;
use crate::actions::{GoToTab, NewQuery, ToggleDetails, button_for};

pub const HEIGHT: Pixels = px(44.);
/// Room for the close, minimise and zoom buttons when no sidebar is behind them.
const WINDOW_BUTTONS_WIDTH: Pixels = px(84.);
/// Always left empty beside the tabs, so a full tab bar can still move the window.
const DRAG_AREA_MIN_WIDTH: Pixels = px(40.);
const TAB_GAP: Pixels = px(2.);

/// Moves the window, as the title bar it replaces would.
pub fn drag_area() -> Div {
    div().on_mouse_down(MouseButton::Left, |event, window, _| {
        match event.click_count {
            2 => window.titlebar_double_click(),
            _ => window.start_window_move(),
        }
    })
}

pub fn tab_bar(shell: &Shell, window: &Window, cx: &Context<Shell>) -> impl IntoElement + use<> {
    let tokens = cx.tokens();
    let left = if shell.sidebar.is_shown() {
        px(12.)
    } else {
        WINDOW_BUTTONS_WIDTH
    };
    div()
        .h(HEIGHT)
        .flex_none()
        .flex()
        .items_center()
        .gap(TAB_GAP)
        .pl(left)
        .pr(px(12.))
        .border_b_1()
        .border_color(tokens.line)
        .child(
            div()
                .id("tabs")
                .min_w_0()
                .flex()
                .gap(TAB_GAP)
                .overflow_x_scroll()
                .track_scroll(&shell.tab_scroll)
                .children(tabs(shell, cx)),
        )
        .child(button_for(
            NewQuery,
            Button::icon_only(IconName::Plus, "New query"),
            window,
        ))
        .child(drag_area().flex_1().min_w(DRAG_AREA_MIN_WIDTH).h_full())
        .child(button_for(
            ToggleDetails,
            Button::icon_only(IconName::DetailsPanel, "Show or hide details"),
            window,
        ))
}

fn tabs(shell: &Shell, cx: &Context<Shell>) -> Vec<Tab> {
    shell
        .tabs
        .iter()
        .enumerate()
        .map(|(position, open)| {
            let id = open.id;
            let tab = Tab::new(("tab", position), open.view.title(cx), open.view.logo(cx))
                .focus_handle(&open.focus)
                .selection(Selection::from(position == shell.tabs.active_position()))
                .on_close(cx.listener(move |shell, _, window, cx| {
                    shell.request_close(id, (window, cx));
                }))
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(GoToTab(position)), cx);
                });
            match open.view.environment(cx) {
                Some(environment) => tab.environment(environment),
                None => tab,
            }
        })
        .collect()
}
