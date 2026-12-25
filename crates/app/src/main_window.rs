use std::rc::Rc;

use datawicket_core::APP_NAME;
use gpui::{
    ActivationPolicy, AnyWindowHandle, App, AppContext, Bounds, Entity, Global, Pixels,
    PlatformDisplay, Size, TitlebarOptions, WeakEntity, WindowBounds, WindowHandle, WindowOptions,
    point, px, size,
};
use gpui_component::Root;
use tokio::sync::watch;

use crate::{
    agents::{self, Guide},
    alert::{self, Afterwards},
    error::AppError,
    menu_bar,
    services::Services,
    shell::{Leaving, Page, SavedLayout, Shell, TITLE_BAR_HEIGHT},
};

enum MainWindow {
    Closed,
    Opening,
    Open(WindowHandle<Root>),
}

struct MainWindowState {
    window: MainWindow,
    /// To show as soon as the window is open.
    page: Option<Page>,
    layout: watch::Sender<SavedLayout>,
    services: Services,
    /// Of the last window.
    shell: Option<WeakEntity<Shell>>,
}

impl Global for MainWindowState {}

/// `layout` holds what the last window looked like, and gets every change to it.
pub fn init(layout: watch::Sender<SavedLayout>, services: Services, cx: &mut App) {
    cx.set_global(MainWindowState {
        window: MainWindow::Closed,
        page: None,
        layout,
        services,
        shell: None,
    });
    cx.set_activation_policy(activation_policy(&MainWindow::Closed));
    cx.on_window_closed(|cx, closed| {
        let state = cx.global_mut::<MainWindowState>();
        let services = state.services.clone();
        if matches!(state.window, MainWindow::Open(window) if window.window_id() == closed) {
            state.window = MainWindow::Closed;
            services.names.update(cx, |names, cx| names.let_go(cx));
        }
        let state = cx.global::<MainWindowState>();
        let policy = activation_policy(&state.window);
        cx.set_activation_policy(policy);
        if cx.windows().is_empty() && !is_open(cx) {
            menu_bar::say_that_it_keeps_running(&services, cx);
        }
    })
    .detach();
}

/// In the Dock and the app switcher only while there is a window to switch to. The small windows
/// come and go on their own.
fn activation_policy(window: &MainWindow) -> ActivationPolicy {
    match window {
        MainWindow::Closed => ActivationPolicy::Accessory,
        MainWindow::Opening | MainWindow::Open(_) => ActivationPolicy::Regular,
    }
}

/// Brings the window to the front, opening it first if needed.
pub fn open(cx: &mut App) {
    // The Dock can ask while an alert is still saying why the app could not start.
    let Some(state) = cx.try_global::<MainWindowState>() else {
        return;
    };
    match state.window {
        MainWindow::Opening => {}
        MainWindow::Open(window) => bring_to_front(window, cx),
        MainWindow::Closed => open_new(cx),
    }
}

/// Asks first when rows would be lost, and then waits for the agents guide. Comes after
/// everything that is going on in the window now, such as the shortcut that asked for it.
pub fn quit(cx: &mut App) {
    cx.defer(|cx| {
        if has_agreed_to_quit(cx) || can_leave_rows(cx) {
            quit_after_guide(cx);
        }
    });
}

/// Without a question about rows.
pub fn quit_after_guide(cx: &mut App) {
    match guide(cx) {
        Some(guide) => agents::quit(&guide, cx),
        None => cx.quit(),
    }
}

fn guide(cx: &App) -> Option<Entity<Guide>> {
    let state = cx.try_global::<MainWindowState>();
    state.map(|state| state.services.guide.clone())
}

fn has_agreed_to_quit(cx: &App) -> bool {
    guide(cx).is_some_and(|guide| guide.read(cx).is_quitting)
}

fn can_leave_rows(cx: &mut App) -> bool {
    let Some(state) = cx.try_global::<MainWindowState>() else {
        return true;
    };
    let (MainWindow::Open(window), Some(shell)) = (&state.window, &state.shell) else {
        return true;
    };
    let (window, shell) = (*window, shell.clone());
    let can_leave = AnyWindowHandle::from(window).update(cx, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.can_leave(Leaving::App, (window, cx)))
    });
    // A window that is gone has nothing to lose.
    let can_leave = can_leave.and_then(|can_leave| can_leave).unwrap_or(true);
    if !can_leave {
        bring_to_front(window, cx);
    }
    can_leave
}

/// Brings the window to the front with this page.
pub fn open_page(page: Page, cx: &mut App) {
    cx.global_mut::<MainWindowState>().page = Some(page);
    open(cx);
    if let MainWindow::Open(window) = cx.global::<MainWindowState>().window {
        show_page(window, cx);
    }
}

fn show_page(window: WindowHandle<Root>, cx: &mut App) {
    let Some(page) = cx.global_mut::<MainWindowState>().page.take() else {
        return;
    };
    let shown = window.update(cx, |root, window, cx| {
        if let Ok(shell) = root.view().clone().downcast::<Shell>() {
            shell.update(cx, |shell, cx| shell.open_page(page, (window, cx)));
        }
    });
    // An error means that it closed just now.
    shown.unwrap_or(());
}

pub fn is_in_front(cx: &App) -> bool {
    match cx.global::<MainWindowState>().window {
        MainWindow::Closed | MainWindow::Opening => false,
        MainWindow::Open(window) => cx.active_window() == Some(window.into()),
    }
}

/// Also while it opens.
pub fn is_open(cx: &App) -> bool {
    match cx.global::<MainWindowState>().window {
        MainWindow::Closed => false,
        MainWindow::Opening | MainWindow::Open(_) => true,
    }
}

fn bring_to_front(window: WindowHandle<Root>, cx: &mut App) {
    cx.activate(true);
    if let Err(error) = window.update(cx, |_, window, _| window.activate_window()) {
        alert::show(AppError::window(&error), Afterwards::KeepRunning, cx);
    }
}

fn open_new(cx: &mut App) {
    // A window can only come to the front once the app is a regular one.
    cx.set_activation_policy(ActivationPolicy::Regular);
    let state = cx.global_mut::<MainWindowState>();
    state.window = MainWindow::Opening;
    let layout = state.layout.clone();
    let services = state.services.clone();
    services.names.update(cx, |names, cx| names.load(cx));
    let options = window_options(&layout.borrow(), cx);
    let opening = cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new((layout, services), window, cx));
        cx.global_mut::<MainWindowState>().shell = Some(shell.downgrade());
        datawicket_ui::window_root(shell, window, cx)
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok(window) => {
                cx.global_mut::<MainWindowState>().window = MainWindow::Open(window);
                bring_to_front(window, cx);
                show_page(window, cx);
            }
            Err(error) => {
                let state = cx.global_mut::<MainWindowState>();
                state.window = MainWindow::Closed;
                let names = state.services.names.clone();
                names.update(cx, |names, cx| names.let_go(cx));
                cx.set_activation_policy(activation_policy(&MainWindow::Closed));
                alert::show(AppError::window(&error), Afterwards::KeepRunning, cx);
            }
        });
    })
    .detach();
}

/// On the display it was on, if that is still connected.
fn window_options(layout: &SavedLayout, cx: &App) -> WindowOptions {
    let is_last = |display: &Rc<dyn PlatformDisplay>| {
        let id = display.uuid().ok().map(|id| id.to_string());
        id.is_some() && id == layout.display
    };
    let last = cx.displays().into_iter().find(is_last);
    let display = last.or_else(|| cx.primary_display());
    let saved = layout.window.filter(|window| {
        display
            .as_ref()
            .is_some_and(|display| can_be_reached(window.get_bounds(), display.bounds().size))
    });
    let default_bounds = WindowBounds::Windowed(Bounds::new(
        point(px(120.), px(80.)),
        size(px(1440.), px(900.)),
    ));
    WindowOptions {
        display_id: display.map(|display| display.id()),
        window_bounds: Some(saved.unwrap_or(default_bounds)),
        window_min_size: Some(size(px(880.), px(520.))),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(15.))),
        }),
        app_owns_titlebar_drag: true,
        ..WindowOptions::default()
    }
}

/// Whether enough of the title bar is on a display of this size to drag the window by.
/// `window` is relative to the display.
fn can_be_reached(window: Bounds<Pixels>, display: Size<Pixels>) -> bool {
    let title_bar = Bounds::new(window.origin, size(window.size.width, TITLE_BAR_HEIGHT));
    let visible = title_bar.intersect(&Bounds::new(point(px(0.), px(0.)), display));
    visible.size.width >= px(120.) && visible.size.height >= TITLE_BAR_HEIGHT / 2.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_no_display_shows_opens_in_the_usual_place() {
        let display = size(px(1512.), px(982.));
        for (left, top, expected) in [
            (0., 0., true),
            (120., 80., true),
            (1300., 900., true),
            (-1000., 80., true),
            (-1400., 80., false),
            (1450., 80., false),
            (120., 970., false),
            (120., -400., false),
        ] {
            let window = Bounds::new(point(px(left), px(top)), size(px(1440.), px(900.)));
            assert_eq!(can_be_reached(window, display), expected, "{left}, {top}");
        }
    }

    #[test]
    fn leaves_the_dock_with_the_main_window() {
        let policy = |window| activation_policy(&window);
        assert_eq!(policy(MainWindow::Closed), ActivationPolicy::Accessory);
        assert_eq!(policy(MainWindow::Opening), ActivationPolicy::Regular);
    }
}
