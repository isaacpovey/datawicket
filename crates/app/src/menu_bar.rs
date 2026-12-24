use std::sync::Arc;

use datawicket_core::APP_NAME;
use gpui::{App, Global};
use tokio::sync::mpsc;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{error::AppError, main_window};

const GLYPH: &[u8] = include_bytes!("../../../docs/plan/icon/glyph.svg");
/// Turns the 24 px drawing into 36 px once GPUI has doubled it: 18 points on a Retina screen.
const GLYPH_SCALE: f32 = 0.75;

const OPEN: &str = "open";
const QUIT: &str = "quit";

/// The icon goes away when this is dropped.
struct MenuBar {
    _icon: TrayIcon,
}

impl Global for MenuBar {}

pub fn show(cx: &mut App) -> Result<(), AppError> {
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu()?))
        .with_icon_templated(glyph(cx)?)
        .with_tooltip(APP_NAME)
        .build()?;
    cx.set_global(MenuBar { _icon: icon });
    act_on_clicks(cx);
    Ok(())
}

fn menu() -> Result<Menu, AppError> {
    let menu = Menu::new();
    menu.append_items(&[
        &MenuItem::new("No approvals waiting", false, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(OPEN, format!("Open {APP_NAME}"), true, None),
        &MenuItem::new("Pause agents", false, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(QUIT, format!("Quit {APP_NAME}"), true, None),
    ])?;
    Ok(menu)
}

/// macOS tints a template image itself and reads only its alpha channel.
fn glyph(cx: &App) -> Result<Icon, AppError> {
    let image = cx
        .svg_renderer()
        .render_single_frame(GLYPH, GLYPH_SCALE)
        .map_err(|error| AppError::menu_bar_glyph(&error))?;
    let size = image.size(0);
    let pixels = image.as_bytes(0).unwrap_or_default().to_vec();
    Icon::from_rgba(pixels, size.width.into(), size.height.into())
        .map_err(|error| AppError::menu_bar_glyph(&error))
}

fn act_on_clicks(cx: &App) {
    let (clicks, mut clicked) = mpsc::unbounded_channel();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        // Fails only once the app is quitting.
        clicks.send(event).ok();
    })));
    cx.spawn(async move |cx| {
        while let Some(event) = clicked.recv().await {
            cx.update(|cx| match event.id.as_ref() {
                OPEN => main_window::open(cx),
                QUIT => main_window::quit(cx),
                _ => {}
            });
        }
    })
    .detach();
}
