mod layout;
mod sidebar;
mod tabs;
#[cfg(test)]
mod tests;
mod title_bar;
mod view;

use datawicket_core::connection::TabId;
use datawicket_ui::{ActiveTokens, Button, EmptyState, window_surface};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled, Subscription, Window,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{
    WindowExt,
    resizable::{ResizableState, h_resizable, resizable_panel},
};
use tokio::sync::watch;

pub use layout::{SavedLayout, SavedTab, TabKind};
pub use view::{Content, View};

use self::{
    layout::Panel,
    sidebar::Sidebar,
    tabs::Tabs,
    view::{OpenView, open_view},
};
use crate::actions::{
    CloseTab, CloseWindow, GoToTab, Minimize, NewQuery, ShowDetails, ToggleDetails, ToggleSidebar,
    Zoom, button_for,
};
use crate::{console::only_connection, services::Services};

struct OpenTab {
    id: TabId,
    kind: TabKind,
    view: Box<dyn View>,
    focus: FocusHandle,
    _changes: Vec<Subscription>,
}

impl OpenTab {
    fn new(
        saved: &SavedTab,
        services: &Services,
        (window, cx): (&mut Window, &mut Context<Shell>),
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let (id, kind) = (saved.id, saved.kind);
        // GPUI drops a redraw asked for while it reports a focus change, so ask afterwards.
        let scroll_on_focus = cx.on_focus(&focus, window, move |_, window, cx| {
            cx.defer_in(window, move |shell, _, cx| shell.scroll_to_tab(id, cx));
        });
        let OpenView { view, mut changes } = open_view(saved, services, (window, cx));
        changes.push(scroll_on_focus);
        Self {
            id,
            kind,
            view,
            focus,
            _changes: changes,
        }
    }

    fn saved(&self, cx: &App) -> SavedTab {
        let Content { connection, text } = self.view.content(cx);
        SavedTab {
            id: self.id,
            kind: self.kind,
            connection,
            text,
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
    services: Services,
}

impl Shell {
    pub fn new(
        (layout, services): (watch::Sender<SavedLayout>, Services),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = layout.borrow().clone();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe_window_bounds(window, |shell, window, cx| shell.save(window, cx))
            .detach();
        // The sidebar asks which actions are handled, and the first frame is what answers that.
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        // A control that goes away takes the focus with it, and no shortcut works after that.
        cx.on_focus_lost(window, |_, window, cx| {
            cx.defer_in(window, |shell, window, cx| {
                shell.focus_active_tab(window, cx)
            });
        })
        .detach();
        let tabs = saved
            .tabs
            .into_iter()
            .map(|tab| OpenTab::new(&tab, &services, (window, cx)))
            .collect();
        let tabs = Tabs::restore(tabs, saved.active_tab);
        let tab_scroll = ScrollHandle::new();
        tab_scroll.scroll_to_item(tabs.active_position());
        if let Some(tab) = tabs.active() {
            tab.view.focus(window, cx);
        }
        Self {
            tabs,
            tab_scroll,
            sidebar: saved.sidebar,
            sidebar_split: new_split(cx),
            details: saved.details,
            details_split: new_split(cx),
            focus,
            layout,
            services,
        }
    }

    fn save(&self, window: &Window, cx: &App) {
        self.layout.send_replace(SavedLayout {
            window: Some(window.window_bounds()),
            sidebar: self.sidebar,
            details: self.details,
            tabs: self.tabs.iter().map(|tab| tab.saved(cx)).collect(),
            active_tab: self.tabs.active_position(),
        });
    }

    fn show_active_tab(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(self.tabs.active_position());
        self.focus_active_tab(window, cx);
        self.save(window, cx);
        cx.notify();
    }

    fn focus_active_tab(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            Some(tab) => tab.view.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
    }

    fn scroll_to_tab(&self, id: TabId, cx: &mut Context<Self>) {
        if let Some(position) = self.tabs.iter().position(|tab| tab.id == id) {
            self.tab_scroll.scroll_to_item(position);
            cx.notify();
        }
    }

    /// On the connection of the tab in front, or the only one there is.
    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = SavedTab {
            connection: self
                .tabs
                .active()
                .and_then(|tab| tab.view.content(cx).connection)
                .or_else(|| only_connection(self.services.known.read(cx))),
            ..SavedTab::new(TabKind::Console)
        };
        let tab = OpenTab::new(&query, &self.services, (window, cx));
        self.tabs.open(tab);
        self.show_active_tab(window, cx);
    }

    /// With no tab left to close, closes the window instead.
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            None => window.remove_window(),
            Some(tab) => match tab.view.lost_on_close(cx) {
                Some(lost) => ask_before_closing(lost, (window, cx)),
                None => self.close_active_tab(window, cx),
            },
        }
    }

    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.close_active();
        self.show_active_tab(window, cx);
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar = self.sidebar.toggled();
        self.sidebar_split = new_split(cx);
        self.save(window, cx);
        cx.notify();
    }

    fn toggle_details(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.details = self.details.toggled();
        self.details_split = new_split(cx);
        self.save(window, cx);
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
                        shell.save(window, cx);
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

/// Nothing reaches the shell while the question is open, so the tab in front stays the same.
fn ask_before_closing(lost: SharedString, (window, cx): (&mut Window, &mut Context<Shell>)) {
    let shell = cx.entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let shell = shell.clone();
        alert
            .title("Close this tab?")
            .description(lost.clone())
            .show_cancel(true)
            .ok_text("Close and delete")
            .on_ok(move |_, window, cx| {
                shell.update(cx, |shell, cx| shell.close_active_tab(window, cx));
                true
            })
    });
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
                        shell.save(window, cx);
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
            .on_action(cx.listener(|shell, _: &ShowDetails, window, cx| {
                if !shell.details.is_shown() {
                    shell.toggle_details(window, cx);
                }
            }))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .child(panels)
    }
}
