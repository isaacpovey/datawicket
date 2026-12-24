mod actions;
mod alert;
mod bridge;
mod complete;
mod connection_form;
mod connections;
mod console;
mod data;
mod error;
mod gallery_window;
mod grid;
mod history;
mod launch;
mod main_window;
mod menu_bar;
mod palette;
mod playground;
mod quitting;
mod saved;
mod saved_tabs;
mod saved_tree;
mod saved_window;
mod search_list;
mod services;
mod settings;
mod shell;
mod sidebar;
mod single_copy;
mod store_changes;
mod structure;
#[cfg(test)]
mod test_world;
mod tree;

use std::{env, path::PathBuf, sync::Arc};

use datawicket_aws::AwsSession;
use datawicket_core::APP_NAME;
use datawicket_store::{
    Catalogs, History, SavedQueries, SavedQuery, Settings, Store, StoreError, Tabs,
};
use datawicket_ui::{Appearance, Assets};
use gpui::{App, AppContext, Application, QuitMode};
use tokio::{runtime::Runtime, sync::watch};

use crate::{
    alert::Afterwards,
    bridge::Bridge,
    complete::{SuggestedNames, Suggesting},
    connections::Backend,
    console::Workers,
    error::AppError,
    launch::Launch,
    palette::{KnownNames, NameSource},
    quitting::{Saving, Unfinished},
    saved::KnownQueries,
    saved_tabs::{Restored, TabSaver},
    saved_tree::SavedTree,
    services::{KnownConnections, LastChange, Services},
    shell::{SavedLayout, SavedTab},
    sidebar::SavedConnections,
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
    window: Result<SavedLayout, StoreError>,
    connections: SavedTree,
    queries: Vec<SavedQuery>,
    appearance: Result<Appearance, StoreError>,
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
    let settings = Settings::new(backend.store.clone());
    Ok(Saved {
        tabs: saved_tabs::load(&Tabs::new(backend.store.clone())).await?,
        window: saved_window::load(&settings).await,
        connections: backend.list().load().await?,
        queries: SavedQueries::new(backend.store.clone()).load().await?,
        appearance: settings::load_appearance(&settings).await,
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
    follow_appearance(saved.appearance, cx);
    let store = backend.store.clone();
    let services = services((backend, bridge), (saved.connections, saved.queries), cx);
    let Restored { tabs, unreadable } = saved.tabs;
    let layout = watch::Sender::new(SavedLayout {
        tabs: tabs.clone(),
        ..usable(saved.window, cx)
    });
    let settings = Settings::new(store.clone());
    let unfinished = Unfinished {
        workers: services.workers.clone(),
        connections: services.connections.clone(),
        changes: services.saved.clone(),
        tabs: save_tabs((store, tabs, layout.subscribe()), bridge, cx),
        window: saved_window::save_changes((settings, layout.subscribe()), bridge, cx),
    };
    unfinished.finish_on_quit(bridge, cx);
    main_window::init(layout, services, cx);
    if !unreadable.is_empty() {
        let error = AppError::TabsNotRestored(unreadable);
        alert::show(error, Afterwards::KeepRunning, cx);
    }
    menu_bar::show(cx)
}

fn services(
    (backend, bridge): (Backend, &Bridge),
    (connections, queries): (SavedTree, Vec<SavedQuery>),
    cx: &mut App,
) -> Services {
    let list = backend.list();
    let known = cx.new(|cx| KnownConnections::new(connections, (list, bridge), cx));
    let names = NameSource::new(
        backend.connections.clone(),
        Catalogs::new(backend.store.clone()),
        bridge.clone(),
    );
    let names = cx.new(|cx| KnownNames::new((names, &known), cx));
    let suggesting = Suggesting {
        known: names.clone(),
        connections: backend.connections.clone(),
        history: History::new(backend.store.clone()),
        bridge: bridge.clone(),
    };
    let profiles = backend.aws.clone();
    Services {
        bridge: bridge.clone(),
        engines: backend.engines,
        saved: SavedConnections::new(
            datawicket_store::Connections::new(backend.store.clone()),
            backend.secrets,
        ),
        tunnels: backend.tunnels,
        aws: backend.aws,
        sign_in_to_aws: Arc::new(move |profile| {
            let aws = AwsSession {
                profiles: profiles.clone(),
            };
            Box::pin(async move { aws.sign_in(&profile).await })
        }),
        home: backend.home,
        last_change: LastChange::default(),
        connections: backend.connections,
        workers: Workers::default(),
        names,
        suggested: cx.new(|_| SuggestedNames::new(suggesting)),
        queries: cx.new(|cx| KnownQueries::new(queries, (&backend.store, bridge), cx)),
        known,
        store: backend.store,
    }
}

/// Before the first window opens, so that it never shows another theme.
fn follow_appearance(saved: Result<Appearance, StoreError>, cx: &mut App) {
    match saved {
        Ok(appearance) => appearance.choose(cx),
        Err(error) => {
            let error = AppError::SettingsNotRead(error);
            alert::show(error, Afterwards::KeepRunning, cx);
        }
    }
}

/// A window in the usual place is better than none.
fn usable(window: Result<SavedLayout, StoreError>, cx: &App) -> SavedLayout {
    window.unwrap_or_else(|error| {
        let error = AppError::WindowNotRestored(error);
        alert::show(error, Afterwards::KeepRunning, cx);
        SavedLayout::default()
    })
}

fn save_tabs(
    (store, saved, layout): (Store, Vec<SavedTab>, watch::Receiver<SavedLayout>),
    bridge: &Bridge,
    cx: &App,
) -> Saving {
    Saving::start(
        |finish, failures| {
            let saver = TabSaver {
                tabs: Tabs::new(store),
                saved,
                layout,
                finish,
                failures,
            };
            saver.save_changes()
        },
        AppError::TabsNotSaved,
        (bridge, cx),
    )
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
