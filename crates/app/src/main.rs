mod actions;
mod alert;
mod bridge;
mod connections;
mod error;
mod gallery_window;
mod launch;
mod main_window;
mod menu_bar;
mod shell;
mod single_copy;

use std::{env, path::PathBuf};

use datawicket_core::APP_NAME;
use datawicket_runtime::Connections;
use datawicket_ui::Assets;
use gpui::{App, Application, QuitMode};
use tokio::{runtime::Runtime, sync::watch};

use crate::{
    alert::Afterwards,
    bridge::Bridge,
    error::AppError,
    launch::Launch,
    shell::SavedLayout,
    single_copy::{Claim, FirstCopy, WindowRequests},
};

fn main() {
    if let Err(error) = start() {
        alert::show_before_launch(&error);
    }
}

fn start() -> Result<(), AppError> {
    match Launch::from_arguments(env::args().skip(1))? {
        Launch::Gallery => {
            application().run(|cx| quit_on_error(open_gallery(cx), cx));
            Ok(())
        }
        launch @ (Launch::WithWindow | Launch::InBackground) => {
            match single_copy::claim(&app_folder()?)? {
                Claim::First(copy) => run_first_copy(launch, copy),
                Claim::Another(other) if launch == Launch::WithWindow => other.ask_to_open_window(),
                Claim::Another(_) => Ok(()),
            }
        }
    }
}

fn run_first_copy(launch: Launch, copy: FirstCopy) -> Result<(), AppError> {
    let FirstCopy {
        lock: _lock,
        requests,
    } = copy;
    let runtime = Runtime::new().map_err(AppError::Runtime)?;
    let connections = runtime.block_on(connections::open(&app_folder()?))?;
    let bridge = Bridge::new(runtime.handle().clone());
    let application = application();
    application.on_reopen(main_window::open);
    application.run(move |cx| {
        close_on_quit(connections, cx);
        let opened = set_up(cx).map(|()| {
            open_window_on_request(requests, &bridge, cx);
            if launch == Launch::WithWindow {
                main_window::open(cx);
            }
        });
        quit_on_error(opened, cx);
    });
    Ok(())
}

fn application() -> Application {
    gpui_platform::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::Explicit)
}

fn app_folder() -> Result<PathBuf, AppError> {
    env::home_dir()
        .map(|home| home.join("Library/Application Support").join(APP_NAME))
        .ok_or(AppError::NoHomeFolder)
}

fn open_gallery(cx: &mut App) -> Result<(), AppError> {
    datawicket_ui::init(cx)?;
    gallery_window::open(cx);
    Ok(())
}

fn set_up(cx: &mut App) -> Result<(), AppError> {
    datawicket_ui::init(cx)?;
    actions::init(cx);
    main_window::init(watch::Sender::new(SavedLayout::default()), cx);
    menu_bar::show(cx)
}

fn close_on_quit(connections: Connections, cx: &App) {
    cx.on_app_quit(move |_| {
        let connections = connections.clone();
        async move { connections.shut_down().await }
    })
    .detach();
}

fn open_window_on_request(requests: WindowRequests, bridge: &Bridge, cx: &App) {
    let mut requests = bridge.stream(|sender| requests.forward(sender));
    cx.spawn(async move |cx| {
        while let Some(request) = requests
            .next()
            .await
            .unwrap_or_else(|panic| Some(Err(panic.into())))
        {
            cx.update(|cx| match request {
                Ok(()) => main_window::open(cx),
                Err(error) => alert::show(
                    AppError::StoppedListening(error),
                    Afterwards::KeepRunning,
                    cx,
                ),
            });
        }
    })
    .detach();
}

fn quit_on_error(result: Result<(), AppError>, cx: &App) {
    if let Err(error) = result {
        alert::show(error, Afterwards::Quit, cx);
    }
}
