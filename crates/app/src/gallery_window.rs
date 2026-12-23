use datawicket_ui::Gallery;
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

use crate::{
    alert::{self, Afterwards},
    error::AppError,
};

/// Runs beside a normal copy of the app, and quits with its window.
pub fn open(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1000.), px(1000.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("DataWicket components".into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    };
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let opening = cx.open_window(options, |window, cx| {
        let gallery = cx.new(|_| Gallery);
        datawicket_ui::window_root(gallery, window, cx)
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok(_) => cx.activate(true),
            Err(error) => {
                alert::show(AppError::window(&error), Afterwards::Quit, cx);
            }
        });
    })
    .detach();
}
