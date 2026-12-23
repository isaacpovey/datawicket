use datawicket_ui::{ActiveTokens, Button, IconName, Selection, Tab};
use gpui::{
    App, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Styled,
    Window, div, px,
};

use super::Shell;
use crate::actions::{GoToTab, NewQuery, ToggleDetails, button_for};

pub const HEIGHT: Pixels = px(44.);
/// Room for the close, minimise and zoom buttons when no sidebar is behind them.
const WINDOW_BUTTONS_WIDTH: Pixels = px(84.);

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
        .gap(px(2.))
        .pl(left)
        .pr(px(12.))
        .border_b_1()
        .border_color(tokens.line)
        .children(tabs(shell, cx))
        .child(button_for(
            NewQuery,
            Button::icon_only(IconName::Plus, "New query"),
            window,
        ))
        .child(drag_area().flex_1().h_full())
        .child(button_for(
            ToggleDetails,
            Button::icon_only(IconName::DetailsPanel, "Show or hide details"),
            window,
        ))
}

fn tabs(shell: &Shell, cx: &App) -> Vec<Tab> {
    shell
        .tabs
        .iter()
        .enumerate()
        .map(|(position, open)| {
            let tab = Tab::new(("tab", position), open.view.title(cx), open.view.logo(cx))
                .selection(Selection::from(position == shell.tabs.active_position()))
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(GoToTab(position + 1)), cx);
                });
            match open.view.environment(cx) {
                Some(environment) => tab.environment(environment),
                None => tab,
            }
        })
        .collect()
}
