mod layout;
mod leaving;
mod opening;
mod pages;
mod tabs;
#[cfg(test)]
mod tests;
mod title_bar;
mod view;

use datawicket_core::connection::TabId;
use datawicket_ui::{ActiveTokens, Button, ButtonKind, EmptyState, window_surface};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled, Subscription, Window,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{
    WindowExt,
    dialog::DialogId,
    resizable::{ResizableState, h_resizable, resizable_panel},
};
use tokio::sync::watch;

pub use layout::{Panel, SavedLayout, SavedTab, TabKind, Visibility};
pub use leaving::Leaving;
pub use pages::Page;
pub use title_bar::{HEIGHT as TITLE_BAR_HEIGHT, drag_area};
pub use view::{Content, View};

use self::{
    opening::OpenPalette,
    tabs::Tabs,
    view::{OpenView, open_view},
};
use crate::{
    actions::{NewConnection, NewQuery, button_for},
    agents::MainWindowSheet,
    connection_form::ConnectionForm,
    data::ObjectTab,
    services::Services,
    sidebar::{InFront, Sidebar},
};

/// What a tab is for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// Comes back after a restart.
    Work(TabKind),
    /// Gone after a restart, because half a connection is worth little and may hold a password.
    Form(Entity<ConnectionForm>),
    /// Gone after a restart too, because it only shows what is saved elsewhere.
    Page(Page),
    /// Gone after a restart too, because only the server knows what is in it.
    Object(Entity<ObjectTab>),
}

struct OpenTab {
    id: TabId,
    purpose: Purpose,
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
        let view = open_view(saved, services, (window, cx));
        Self::showing(view, (saved.id, Purpose::Work(saved.kind)), (window, cx))
    }

    fn showing(
        OpenView { view, mut changes }: OpenView,
        (id, purpose): (TabId, Purpose),
        (window, cx): (&mut Window, &mut Context<Shell>),
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        // GPUI drops a redraw asked for while it reports a focus change, so ask afterwards.
        let scroll_on_focus = cx.on_focus(&focus, window, move |_, window, cx| {
            cx.defer_in(window, move |shell, _, cx| shell.scroll_to_tab(id, cx));
        });
        changes.push(scroll_on_focus);
        Self {
            id,
            purpose,
            view,
            focus,
            _changes: changes,
        }
    }

    fn saved(&self, cx: &App) -> Option<SavedTab> {
        let Purpose::Work(kind) = self.purpose else {
            return None;
        };
        let Content {
            connection,
            database,
            schema,
            text,
            saved_query,
        } = self.view.content(cx);
        Some(SavedTab {
            id: self.id,
            kind,
            connection,
            database,
            schema,
            text,
            saved_query,
        })
    }
}

/// The frame every screen sits in.
pub struct Shell {
    tabs: Tabs<OpenTab>,
    tab_scroll: ScrollHandle,
    connections: Entity<Sidebar>,
    sidebar: Panel,
    sidebar_split: Entity<ResizableState>,
    details: Panel,
    details_split: Entity<ResizableState>,
    palette: Option<OpenPalette>,
    _connect_sheet: Entity<MainWindowSheet>,
    /// The last question before leaving.
    asked_to_leave: Option<DialogId>,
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
                shell.take_lost_focus(window, cx);
            });
        })
        .detach();
        Self::ask_before_closing(window, cx);
        let tabs = saved
            .tabs
            .into_iter()
            .map(|tab| OpenTab::new(&tab, &services, (window, cx)))
            .collect();
        let tabs = Tabs::restore(tabs, saved.active_tab);
        let folded = saved.collapsed_folders;
        let connections =
            cx.new(|cx| Sidebar::new((services.clone(), focus.clone(), folded), window, cx));
        cx.subscribe_in(&connections, window, |shell, _, event, window, cx| {
            shell.follow_sidebar(event, (window, cx));
        })
        .detach();
        let tab_scroll = ScrollHandle::new();
        tab_scroll.scroll_to_item(tabs.active_position());
        if let Some(tab) = tabs.active() {
            tab.view.focus(window, cx);
        }
        Self {
            tabs,
            tab_scroll,
            connections,
            sidebar: saved.sidebar,
            sidebar_split: new_split(cx),
            details: saved.details,
            details_split: new_split(cx),
            palette: None,
            _connect_sheet: cx.new(|cx| MainWindowSheet::new(services.clone(), (window, cx))),
            asked_to_leave: None,
            focus,
            layout,
            services,
        }
    }

    fn save(&self, window: &Window, cx: &App) {
        self.layout.send_replace(SavedLayout {
            window: Some(window.window_bounds()),
            display: window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .map(|id| id.to_string()),
            sidebar: self.sidebar,
            details: self.details,
            tabs: self.tabs.iter().filter_map(|tab| tab.saved(cx)).collect(),
            active_tab: self
                .tabs
                .iter()
                .take(self.tabs.active_position())
                .filter(|tab| matches!(tab.purpose, Purpose::Work(_)))
                .count(),
            collapsed_folders: self.connections.read(cx).collapsed().clone(),
        });
    }

    fn show_active_tab(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(self.tabs.active_position());
        let in_front = match self.tabs.active().map(|tab| &tab.purpose) {
            Some(Purpose::Page(page)) => Some(InFront::Page(*page)),
            Some(Purpose::Object(tab)) => {
                let (connection, object) = tab.read(cx).subject();
                Some(InFront::Object(connection, object.clone()))
            }
            Some(Purpose::Work(_) | Purpose::Form(_)) | None => None,
        };
        self.connections
            .update(cx, |sidebar, cx| sidebar.mark(in_front, cx));
        self.focus_active_tab(window, cx);
        self.save(window, cx);
        cx.notify();
    }

    /// Not from a dialog. One that closes gives it to the dialog below by itself.
    fn take_lost_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            self.focus_active_tab(window, cx);
        }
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

    fn go_to_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar.is_shown() {
            self.toggle_sidebar(window, cx);
        }
        self.connections.focus_handle(cx).focus(window, cx);
    }

    /// With no tab left to close, closes the window instead.
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            None => self.close_window(window, cx),
            Some(tab) => self.request_close(tab.id, (window, cx)),
        }
    }

    fn request_close(&mut self, id: TabId, (window, cx): (&mut Window, &mut Context<Self>)) {
        let lost = self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .and_then(|tab| tab.view.lost_on_close(cx));
        match lost {
            Some(lost) => ask_before_closing((id, lost), (window, cx)),
            None => self.close_by_id(id, (window, cx)),
        }
    }

    fn close_by_id(&mut self, id: TabId, (window, cx): (&mut Window, &mut Context<Self>)) {
        let Some(position) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if position == self.tabs.active_position() {
            self.tabs.close_active();
            self.show_active_tab(window, cx);
        } else {
            self.tabs.close(position);
            self.save(window, cx);
            cx.notify();
        }
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar = self.sidebar.toggled();
        self.sidebar_split = new_split(cx);
        self.save(window, cx);
        cx.notify();
    }

    fn show_details(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.details.is_shown() {
            self.toggle_details(window, cx);
        }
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
            .unwrap_or_else(|| EmptyState::title_only("No row selected").into_any_element())
    }

    fn content(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let column = div().size_full().flex().flex_col();
        match self.tabs.active() {
            None if self.services.known.read(cx).tree.is_empty() => {
                column.child(no_connections(window))
            }
            None => column.child(nothing_open(window)),
            Some(tab) => column
                .child(div().flex_1().min_h_0().child(tab.view.render(window, cx)))
                .when_some(tab.view.footer(window, cx), |column, content| {
                    column.child(footer(content, cx))
                }),
        }
    }
}

fn ask_before_closing(
    (id, lost): (TabId, SharedString),
    (window, cx): (&mut Window, &mut Context<Shell>),
) {
    let shell = cx.entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let shell = shell.clone();
        alert
            .title("Close this tab?")
            .description(lost.clone())
            .show_cancel(true)
            .ok_text("Discard and close")
            .on_ok(move |_, window, cx| {
                shell.update(cx, |shell, cx| shell.close_by_id(id, (window, cx)));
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
    EmptyState::title_only("No tabs open").action(button_for(
        NewQuery,
        Button::new("New query"),
        window,
    ))
}

fn no_connections(window: &Window) -> EmptyState {
    EmptyState::title_only("No connections").action(button_for(
        NewConnection,
        Button::new("Add a connection").kind(ButtonKind::Primary),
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
                    .child(self.connections.clone()),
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
        let palette = self.palette.as_ref().map(|open| {
            div()
                .absolute()
                .top(px(120.))
                .left_0()
                .w_full()
                .px(px(20.))
                .flex()
                .justify_center()
                .child(open.palette.clone())
        });
        Self::with_actions(window_surface(cx).track_focus(&self.focus), cx)
            .relative()
            .child(panels)
            .children(palette)
    }
}
