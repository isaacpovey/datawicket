mod layout;
mod sidebar;
mod tabs;
mod title_bar;
mod view;

use datawicket_core::connection::TabId;
use datawicket_ui::{ActiveTokens, Button, EmptyState, window_surface};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel};
use tokio::sync::watch;

pub use layout::SavedLayout;

use self::{
    layout::{Panel, SavedTab, TabKind},
    sidebar::Sidebar,
    tabs::Tabs,
    view::{View, open_view},
};
use crate::actions::{
    CloseTab, CloseWindow, GoToTab, Minimize, NewQuery, ToggleDetails, ToggleSidebar, Zoom,
    button_for,
};

struct OpenTab {
    saved: SavedTab,
    view: Box<dyn View>,
}

impl From<SavedTab> for OpenTab {
    fn from(saved: SavedTab) -> Self {
        Self {
            view: open_view(saved.kind),
            saved,
        }
    }
}

/// The frame every screen sits in.
pub struct Shell {
    tabs: Tabs<OpenTab>,
    sidebar: Panel,
    sidebar_split: Entity<ResizableState>,
    details: Panel,
    details_split: Entity<ResizableState>,
    focus: FocusHandle,
    layout: watch::Sender<SavedLayout>,
}

impl Shell {
    pub fn new(
        layout: watch::Sender<SavedLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = layout.borrow().clone();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_window_bounds(window, |shell, window, _| shell.save(window))
            .detach();
        // The sidebar asks which actions are handled, and the first frame is what answers that.
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        Self {
            tabs: Tabs::restore(
                saved.tabs.into_iter().map(OpenTab::from).collect(),
                saved.active_tab,
            ),
            sidebar: saved.sidebar,
            sidebar_split: new_split(cx),
            details: saved.details,
            details_split: new_split(cx),
            focus,
            layout,
        }
    }

    fn save(&self, window: &Window) {
        self.layout.send_replace(SavedLayout {
            window: Some(window.window_bounds()),
            sidebar: self.sidebar,
            details: self.details,
            tabs: self.tabs.iter().map(|tab| tab.saved.clone()).collect(),
            active_tab: self.tabs.active_position(),
        });
    }

    fn changed(&self, window: &Window, cx: &mut Context<Self>) {
        self.save(window);
        cx.notify();
    }

    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.open(OpenTab::from(SavedTab {
            id: TabId::generate(),
            kind: TabKind::Query,
        }));
        self.focus.focus(window, cx);
        self.changed(window, cx);
    }

    /// With no tab left to close, closes the window instead.
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            None => window.remove_window(),
            Some(tab) if tab.view.can_close(cx) => {
                self.tabs.close_active();
                self.focus.focus(window, cx);
                self.changed(window, cx);
            }
            Some(_) => {}
        }
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = self.tabs.active().map(|tab| &tab.view);
        let details = view
            .and_then(|view| view.details(window, cx))
            .unwrap_or_else(|| {
                EmptyState::new("Nothing selected", "Select a row to see its details here.")
                    .into_any_element()
            });
        h_resizable("body")
            .with_state(&self.details_split)
            .child(resizable_panel().child(self.content(window, cx)))
            .child(
                resizable_panel()
                    .size(self.details.width)
                    .size_range(px(240.)..px(560.))
                    .fixed()
                    .visible(self.details.is_shown())
                    .child(details),
            )
            .on_resize(
                cx.listener(|shell, panels: &Entity<ResizableState>, window, cx| {
                    if let Some(width) = panels.read(cx).sizes().get(1) {
                        shell.details = shell.details.resized(*width);
                        shell.save(window);
                    }
                }),
            )
    }

    fn content(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let column = div().size_full().flex().flex_col();
        match self.tabs.active() {
            None => column.child(nothing_open(window)),
            Some(tab) => column
                .child(div().flex_1().min_h_0().child(tab.view.render(window, cx)))
                .when_some(tab.view.footer(window, cx), |column, content| {
                    column.child(footer(content, cx))
                }),
        }
    }
}

/// gpui-component gives a panel that starts hidden its smallest width when it is first shown.
/// A new state on every change makes it take the saved width instead.
fn new_split(cx: &mut App) -> Entity<ResizableState> {
    cx.new(|_| ResizableState::default())
}

fn nothing_open(window: &Window) -> EmptyState {
    EmptyState::new("Nothing open", "Start a query, or open a table.").action(button_for(
        NewQuery,
        Button::new("New query"),
        window,
    ))
}

fn footer(content: AnyElement, cx: &Context<Shell>) -> Div {
    let tokens = cx.tokens();
    div()
        .h(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(16.))
        .border_t_1()
        .border_color(tokens.line)
        .text_size(px(12.))
        .text_color(tokens.muted)
        .child(content)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = div()
            .size_full()
            .flex()
            .flex_col()
            .child(title_bar::tab_bar(self, window, cx))
            .child(div().flex_1().min_h_0().child(self.body(window, cx)));
        let panels = h_resizable("window")
            .with_state(&self.sidebar_split)
            .child(
                resizable_panel()
                    .size(self.sidebar.width)
                    .size_range(px(200.)..px(400.))
                    .fixed()
                    .visible(self.sidebar.is_shown())
                    .child(Sidebar {
                        shell: self.focus.clone(),
                    }),
            )
            .child(resizable_panel().child(main))
            .on_resize(
                cx.listener(|shell, panels: &Entity<ResizableState>, window, cx| {
                    if let Some(width) = panels.read(cx).sizes().first() {
                        shell.sidebar = shell.sidebar.resized(*width);
                        shell.save(window);
                    }
                }),
            );
        window_surface(cx)
            .track_focus(&self.focus)
            .on_action(cx.listener(|shell, _: &NewQuery, window, cx| shell.open_query(window, cx)))
            .on_action(cx.listener(|shell, _: &CloseTab, window, cx| shell.close_tab(window, cx)))
            .on_action(cx.listener(|shell, tab: &GoToTab, window, cx| {
                shell.tabs.activate(tab.0 - 1);
                shell.changed(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleSidebar, window, cx| {
                shell.sidebar = shell.sidebar.toggled();
                shell.sidebar_split = new_split(cx);
                shell.changed(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleDetails, window, cx| {
                shell.details = shell.details.toggled();
                shell.details_split = new_split(cx);
                shell.changed(window, cx);
            }))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .child(panels)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::actions;

    fn open_shell(
        layout: SavedLayout,
        cx: &mut TestAppContext,
    ) -> (
        Entity<Shell>,
        watch::Receiver<SavedLayout>,
        &mut VisualTestContext,
    ) {
        cx.update(|cx| {
            datawicket_ui::init(cx).unwrap();
            actions::init(cx);
        });
        let (sender, saved) = watch::channel(layout);
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(sender, window, cx));
        (shell, saved, cx)
    }

    fn query() -> SavedTab {
        SavedTab {
            id: TabId::generate(),
            kind: TabKind::Query,
        }
    }

    #[gpui::test]
    fn shortcuts_open_reach_and_close_tabs(cx: &mut TestAppContext) {
        let (_, saved, cx) = open_shell(SavedLayout::default(), cx);
        cx.simulate_keystrokes("cmd-t cmd-t cmd-t cmd-1");
        assert_eq!(saved.borrow().tabs.len(), 3);
        assert_eq!(saved.borrow().active_tab, 0);

        let first = saved.borrow().tabs[0].clone();
        cx.simulate_keystrokes("cmd-w");
        assert_eq!(saved.borrow().tabs.len(), 2);
        assert!(!saved.borrow().tabs.contains(&first));
    }

    #[gpui::test]
    fn a_panel_that_started_hidden_opens_at_its_saved_width(cx: &mut TestAppContext) {
        let (shell, _, cx) = open_shell(SavedLayout::default(), cx);
        cx.simulate_keystrokes("alt-cmd-b");
        let widths = shell.read_with(cx, |shell, cx| shell.details_split.read(cx).sizes().clone());
        assert_eq!(widths[1], SavedLayout::default().details.width);
    }

    #[gpui::test]
    fn closing_with_no_tabs_left_closes_the_window(cx: &mut TestAppContext) {
        let (_, _, cx) = open_shell(SavedLayout::default(), cx);
        cx.simulate_keystrokes("cmd-t cmd-w");
        assert_eq!(cx.windows().len(), 1);
        cx.simulate_keystrokes("cmd-w");
        assert_eq!(cx.windows().len(), 0);
    }

    #[gpui::test]
    fn a_new_window_starts_as_the_last_one_ended(cx: &mut TestAppContext) {
        let layout = SavedLayout {
            tabs: vec![query(), query()],
            active_tab: 1,
            ..SavedLayout::default()
        };
        let (_, saved, cx) = open_shell(layout.clone(), cx);
        cx.simulate_keystrokes("cmd-b alt-cmd-b");
        let saved = saved.borrow();
        assert_eq!(saved.tabs, layout.tabs);
        assert_eq!(saved.active_tab, 1);
        assert_eq!(saved.sidebar, layout.sidebar.toggled());
        assert_eq!(saved.details, layout.details.toggled());
    }
}
