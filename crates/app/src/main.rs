mod actions;
mod alert;
mod bridge;
mod connections;
mod console;
mod error;
mod gallery_window;
mod grid;
mod launch;
mod main_window;
mod menu_bar;
mod saved_tabs;
mod services;
mod shell;
mod single_copy;
#[cfg(test)]
mod test_world;

use std::{env, path::PathBuf};

use datawicket_core::APP_NAME;
use datawicket_runtime::Connections;
use datawicket_store::{Store, StoreError, Tabs};
use datawicket_ui::Assets;
use gpui::{App, AppContext, Application, QuitMode};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};
use tokio_util::sync::CancellationToken;

use crate::{
    alert::Afterwards,
    bridge::Bridge,
    connections::Backend,
    console::Exports,
    error::AppError,
    launch::Launch,
    saved_tabs::{Restored, TabSaver},
    services::{KnownConnection, KnownConnections, Services},
    shell::{SavedLayout, SavedTab},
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

/// What was saved before the last quit.
struct Saved {
    tabs: Restored,
    connections: Vec<KnownConnection>,
}

fn run_first_copy(launch: Launch, copy: FirstCopy) -> Result<(), AppError> {
    let FirstCopy {
        lock: _lock,
        requests,
    } = copy;
    let runtime = Runtime::new().map_err(AppError::Runtime)?;
    let backend = runtime.block_on(connections::open(&app_folder()?))?;
    let saved = runtime.block_on(load_saved(&backend))?;
    let bridge = Bridge::new(runtime.handle().clone());
    let application = application();
    application.on_reopen(main_window::open);
    application.run(move |cx| {
        close_on_quit(backend.connections.clone(), cx);
        let opened = set_up((backend, saved, &bridge), cx).map(|()| {
            open_window_on_request(requests, &bridge, cx);
            if launch == Launch::WithWindow {
                main_window::open(cx);
            }
        });
        quit_on_error(opened, cx);
    });
    Ok(())
}

async fn load_saved(backend: &Backend) -> Result<Saved, StoreError> {
    Ok(Saved {
        tabs: saved_tabs::load(&Tabs::new(backend.store.clone())).await?,
        connections: backend.list().load().await?,
    })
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

fn set_up(
    (backend, saved, bridge): (Backend, Saved, &Bridge),
    cx: &mut App,
) -> Result<(), AppError> {
    datawicket_ui::init(cx)?;
    actions::init(cx);
    let list = backend.list();
    let services = Services {
        bridge: bridge.clone(),
        connections: backend.connections,
        exports: Exports::default(),
        known: cx.new(|cx| KnownConnections::new(saved.connections, (list, bridge), cx)),
    };
    end_exports_on_quit(services.exports.clone(), cx);
    let Restored { tabs, unreadable } = saved.tabs;
    let layout = watch::Sender::new(SavedLayout {
        tabs: tabs.clone(),
        ..SavedLayout::default()
    });
    save_tabs((backend.store, tabs, layout.subscribe()), bridge, cx);
    main_window::init(layout, services, cx);
    if !unreadable.is_empty() {
        let error = AppError::TabsNotRestored(unreadable);
        alert::show(error, Afterwards::KeepRunning, cx);
    }
    menu_bar::show(cx)
}

fn save_tabs(
    (store, saved, layout): (Store, Vec<SavedTab>, watch::Receiver<SavedLayout>),
    bridge: &Bridge,
    cx: &App,
) {
    let finish = CancellationToken::new();
    let (failures, mut failed) = mpsc::channel(1);
    let saver = TabSaver {
        tabs: Tabs::new(store),
        saved,
        layout,
        finish: finish.clone(),
        failures,
    };
    let mut saving = Some(bridge.run(saver.save_changes()));
    cx.on_app_quit(move |_| {
        finish.cancel();
        let saving = saving.take();
        async move {
            if let Some(saving) = saving {
                // The app is gone before anybody could read about a failure.
                saving.await.unwrap_or(());
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(error) = failed.recv().await {
            cx.update(|cx| {
                alert::show(AppError::TabsNotSaved(error), Afterwards::KeepRunning, cx);
            });
        }
    })
    .detach();
}

fn close_on_quit(connections: Connections, cx: &App) {
    cx.on_app_quit(move |_| {
        let connections = connections.clone();
        async move { connections.shut_down().await }
    })
    .detach();
}

fn end_exports_on_quit(exports: Exports, cx: &App) {
    cx.on_app_quit(move |_| {
        let exports = exports.clone();
        async move { exports.shut_down().await }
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
