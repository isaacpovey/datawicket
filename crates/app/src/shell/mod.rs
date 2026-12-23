mod layout;
mod sidebar;
mod tabs;
mod title_bar;
mod view;

use datawicket_core::connection::TabId;
use datawicket_ui::{ActiveTokens, Button, EmptyState, window_surface};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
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
    focus: FocusHandle,
    _scroll_on_focus: Subscription,
}

impl OpenTab {
    fn new(saved: SavedTab, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let id = saved.id;
        Self {
            view: open_view(saved.kind),
            saved,
            // GPUI drops a redraw asked for while it reports a focus change, so ask afterwards.
            _scroll_on_focus: cx.on_focus(&focus, window, move |_, window, cx| {
                cx.defer_in(window, move |shell, _, cx| shell.scroll_to_tab(id, cx));
            }),
            focus,
        }
    }
}

/// The frame every screen sits in.
pub struct Shell {
    tabs: Tabs<OpenTab>,
    tab_scroll: ScrollHandle,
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
        let tabs = saved
            .tabs
            .into_iter()
            .map(|tab| OpenTab::new(tab, window, cx))
            .collect();
        let tabs = Tabs::restore(tabs, saved.active_tab);
        let tab_scroll = ScrollHandle::new();
        tab_scroll.scroll_to_item(tabs.active_position());
        Self {
            tabs,
            tab_scroll,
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

    fn show_active_tab(&self, window: &Window, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(self.tabs.active_position());
        self.save(window);
        cx.notify();
    }

    fn scroll_to_tab(&self, id: TabId, cx: &mut Context<Self>) {
        if let Some(position) = self.tabs.iter().position(|tab| tab.saved.id == id) {
            self.tab_scroll.scroll_to_item(position);
            cx.notify();
        }
    }

    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = SavedTab {
            id: TabId::generate(),
            kind: TabKind::Query,
        };
        self.tabs.open(OpenTab::new(query, window, cx));
        self.focus.focus(window, cx);
        self.show_active_tab(window, cx);
    }

    /// With no tab left to close, closes the window instead.
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            None => window.remove_window(),
            Some(tab) if tab.view.can_close(cx) => {
                self.tabs.close_active();
                self.focus.focus(window, cx);
                self.show_active_tab(window, cx);
            }
            Some(_) => {}
        }
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar = self.sidebar.toggled();
        self.sidebar_split = new_split(cx);
        self.save(window);
        cx.notify();
    }

    fn toggle_details(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.details = self.details.toggled();
        self.details_split = new_split(cx);
        self.save(window);
        cx.notify();
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let details = self
            .details
            .is_shown()
            .then(|| self.details_content(window, cx));
        h_resizable("body")
            .with_state(&self.details_split)
            .child(resizable_panel().child(self.content(window, cx)))
            .child(
                resizable_panel()
                    .size(self.details.width)
                    .size_range(px(240.)..px(560.))
                    .fixed()
                    .visible(self.details.is_shown())
                    .children(details),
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

    fn details_content(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.tabs
            .active()
            .and_then(|tab| tab.view.details(window, cx))
            .unwrap_or_else(|| {
                EmptyState::new("Nothing selected", "Select a row to see its details here.")
                    .into_any_element()
            })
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
                shell.tabs.activate(tab.0);
                shell.show_active_tab(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleSidebar, window, cx| {
                shell.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &ToggleDetails, window, cx| {
                shell.toggle_details(window, cx);
            }))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .child(panels)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use datawicket_core::connection::Environment;
    use datawicket_ui::{Icon, IconName};
    use gpui::{Modifiers, SharedString, TestAppContext, VisualTestContext, point, size};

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

    fn twenty_tabs() -> SavedLayout {
        SavedLayout {
            tabs: (0..20).map(|_| query()).collect(),
            active_tab: 19,
            ..SavedLayout::default()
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

    /// Counts how often its details are built.
    struct CountsDetails(Rc<Cell<usize>>);

    impl View for CountsDetails {
        fn title(&self, _: &App) -> SharedString {
            "orders".into()
        }

        fn logo(&self, _: &App) -> Icon {
            IconName::Table.into()
        }

        fn environment(&self, _: &App) -> Option<Environment> {
            None
        }

        fn can_close(&self, _: &App) -> bool {
            true
        }

        fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
            div().into_any_element()
        }

        fn footer(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
            None
        }

        fn details(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
            self.0.set(self.0.get() + 1);
            None
        }
    }

    #[gpui::test]
    fn details_are_built_only_while_their_panel_is_shown(cx: &mut TestAppContext) {
        let (shell, _, cx) = open_shell(SavedLayout::default(), cx);
        let built = Rc::new(Cell::new(0));
        shell.update_in(cx, |shell, window, cx| {
            shell.tabs.open(OpenTab {
                view: Box::new(CountsDetails(built.clone())),
                ..OpenTab::new(query(), window, cx)
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(built.get(), 0);

        cx.simulate_keystrokes("alt-cmd-b");
        assert!(built.get() > 0);
    }

    #[gpui::test]
    fn the_buttons_stay_in_the_window_however_many_tabs_are_open(cx: &mut TestAppContext) {
        let (_, saved, cx) = open_shell(twenty_tabs(), cx);
        cx.simulate_resize(size(px(880.), px(520.)));
        cx.run_until_parked();
        cx.simulate_click(point(px(880. - 26.), px(22.)), Modifiers::none());
        assert!(saved.borrow().details.is_shown());
    }

    #[gpui::test]
    fn the_tab_in_front_or_with_the_keyboard_is_scrolled_into_view(cx: &mut TestAppContext) {
        let (shell, _, cx) = open_shell(twenty_tabs(), cx);
        cx.update(|window, _| window.activate_window());
        let assert_visible = |cx: &mut VisualTestContext, position| {
            let scroll = shell.read_with(cx, |shell, _| shell.tab_scroll.clone());
            let tab = scroll.bounds_for_item(position).unwrap() + scroll.offset();
            assert_eq!(scroll.bounds().intersect(&tab), tab, "tab {position}");
        };
        assert_visible(cx, 19);
        cx.simulate_keystrokes("cmd-1");
        assert_visible(cx, 0);
        cx.simulate_keystrokes("cmd-t");
        assert_visible(cx, 20);
        cx.simulate_keystrokes("cmd-w");
        assert_visible(cx, 19);

        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        assert_visible(cx, 0);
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
