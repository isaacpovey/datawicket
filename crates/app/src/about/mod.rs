//! The window that says which version this is, and under which licences it comes.

mod view;

use datawicket_core::APP_NAME;
use gpui::{
    App, AppContext, Bounds, Global, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions,
    point, px, size,
};
use gpui_component::Root;

use self::view::About;
use crate::{
    alert::{self, Afterwards},
    error::AppError,
};

enum AboutWindow {
    Opening,
    /// It may be closed by now.
    Opened(WindowHandle<Root>),
}

impl Global for AboutWindow {}

/// Brings it to the front if it is open already.
pub fn open(cx: &mut App) {
    match cx.try_global::<AboutWindow>() {
        None => open_new(cx),
        Some(AboutWindow::Opening) => {}
        Some(&AboutWindow::Opened(window)) => window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap_or_else(|_| open_new(cx)),
    }
}

fn open_new(cx: &mut App) {
    cx.set_global(AboutWindow::Opening);
    let bounds = Bounds::centered(None, size(px(700.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(480.), px(360.))),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("About {APP_NAME}").into()),
            // The one macOS draws keeps the theme of the system.
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(15.))),
        }),
        app_owns_titlebar_drag: true,
        ..WindowOptions::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        let about = cx.new(|cx| About::new(window, cx));
        datawicket_ui::window_root(about, window, cx)
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok(window) => cx.set_global(AboutWindow::Opened(window)),
            Err(error) => {
                cx.remove_global::<AboutWindow>();
                alert::show(AppError::window(&error), Afterwards::KeepRunning, cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::actions::{self, CloseTab};

    #[gpui::test]
    fn there_is_one_window_which_can_be_closed_and_opened_again(cx: &mut TestAppContext) {
        cx.update(|cx| {
            datawicket_ui::init(cx).unwrap();
            actions::init(cx);
        });
        for _ in 0..2 {
            for _ in 0..2 {
                cx.update(open);
                cx.update(open);
                cx.run_until_parked();
                assert_eq!(cx.windows().len(), 1);
            }
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.dispatch_action(Box::new(CloseTab), cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert!(cx.windows().is_empty());
        }
    }
}
