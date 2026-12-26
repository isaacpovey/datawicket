use std::time::Duration;

use datawicket_runtime::{Broker, Connections};
use datawicket_store::StoreError;
use gpui::App;
use tokio::{sync::mpsc, time::timeout};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::{
    agents::Serving,
    alert::{self, Afterwards},
    bridge::Bridge,
    console::Workers,
    error::AppError,
    sidebar::SavedConnections,
};

/// Cancelling on a server and removing a file that is half written take a moment.
const FOR_WORKERS: Duration = Duration::from_secs(3);
const FOR_CONNECTIONS: Duration = Duration::from_secs(2);
const FOR_CHANGES: Duration = Duration::from_secs(5);

/// What still has to happen after somebody quit.
pub struct Unfinished {
    pub workers: Workers,
    pub broker: Broker,
    /// `None` when agents cannot connect.
    pub serving: Option<Serving>,
    pub connections: Connections,
    pub changes: SavedConnections,
    pub tabs: Saving,
    pub window: Saving,
}

/// Saves what changes in a window until the app quits.
pub struct Saving {
    finish: CancellationToken,
    /// The error of the last save.
    saved: AbortOnDropHandle<Result<(), StoreError>>,
    failed: fn(StoreError) -> AppError,
}

impl Saving {
    /// `save` gets when to save what is left and end, and where to send errors before that.
    pub fn start<W>(
        save: impl FnOnce(CancellationToken, mpsc::Sender<StoreError>) -> W,
        failed: fn(StoreError) -> AppError,
        (bridge, cx): (&Bridge, &App),
    ) -> Self
    where
        W: Future<Output = Result<(), StoreError>> + Send + 'static,
    {
        let finish = CancellationToken::new();
        let (failures, mut errors) = mpsc::channel(1);
        cx.spawn(async move |cx| {
            while let Some(error) = errors.recv().await {
                cx.update(|cx| alert::show(failed(error), Afterwards::KeepRunning, cx));
            }
        })
        .detach();
        Self {
            saved: bridge.run(save(finish.clone(), failures)),
            finish,
            failed,
        }
    }

    async fn finish(self) -> Result<(), AppError> {
        self.finish.cancel();
        // A save that hangs or panicked has no error to show.
        timeout(FOR_CHANGES, self.saved)
            .await
            .unwrap_or(Ok(Ok(())))
            .unwrap_or(Ok(()))
            .map_err(self.failed)
    }
}

impl Unfinished {
    /// Holds the app until all of it is done, but only for a few seconds.
    pub fn finish_on_quit(self, bridge: &Bridge, cx: &App) {
        let (bridge, mut unfinished) = (bridge.clone(), Some(self));
        cx.on_app_quit(move |cx| {
            // GPUI waits 200 ms for what this returns, and then macOS ends the process.
            if let Some(unfinished) = unfinished.take()
                && let Err(error) = bridge.wait_for(unfinished.finish())
            {
                alert::show_while_quitting(&error, cx);
            }
            async {}
        })
        .detach();
    }

    async fn finish(self) -> Result<(), AppError> {
        let Self {
            workers,
            broker,
            serving,
            connections,
            changes,
            tabs,
            window,
        } = self;
        let disconnect = async {
            // Whatever takes longer ends with the process, and tunnels must not stay behind.
            let work =
                async { tokio::join!(workers.shut_down(), broker.shut_down(), hang_up(serving)) };
            timeout(FOR_WORKERS, work).await.unwrap_or(((), (), ()));
            timeout(FOR_CONNECTIONS, connections.shut_down())
                .await
                .unwrap_or(());
        };
        let change = timeout(FOR_CHANGES, changes.finish());
        let (tabs, window, _, ()) =
            tokio::join!(tabs.finish(), window.finish(), change, disconnect);
        tabs.and(window)
    }
}

async fn hang_up(serving: Option<Serving>) {
    if let Some(serving) = serving {
        serving.finish().await;
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread, time::Instant};

    use datawicket_core::{
        connection::{Connection, Environment, SignIn},
        engine::Limits,
    };
    use datawicket_runtime::AgentRequest;
    use datawicket_store::Settings;
    use gpui::{Entity, TestAppContext, VisualTestContext, px};
    use tokio::{sync::watch, time::sleep};

    use super::*;
    use crate::{
        console::{Console, Scope},
        load_saved, saved_window,
        services::Services,
        shell::{SavedLayout, SavedTab, TabKind},
        sidebar::EditedConnection,
        test_world::{
            OpenBrowser, World,
            programs::{signed, soon_enough},
            slow_secrets::SlowSecrets,
            wait_until,
        },
    };

    /// Longer than GPUI waits by itself.
    const SLOW: Duration = Duration::from_millis(600);

    /// Has nothing to save.
    fn unfinished(services: &Services, cx: &App) -> Unfinished {
        let nothing = || {
            let context = (&services.bridge, cx);
            Saving::start(|_, _| async { Ok(()) }, AppError::TabsNotSaved, context)
        };
        Unfinished {
            workers: services.workers.clone(),
            broker: services.broker.clone(),
            serving: None,
            connections: services.connections.clone(),
            changes: services.saved.clone(),
            tabs: nothing(),
            window: nothing(),
        }
    }

    /// Runs the text in a tab. Quitting waits for `saved` too.
    fn run<'a>(
        (world, text): (&World, &str),
        saved: impl Future<Output = Result<(), StoreError>> + Send + 'static,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Console>, &'a mut VisualTestContext) {
        cx.update(|cx| datawicket_ui::init(cx).unwrap());
        let services = world.services(cx);
        cx.update(|cx| {
            let unfinished = Unfinished {
                tabs: Saving::start(|_, _| saved, AppError::TabsNotSaved, (&services.bridge, cx)),
                ..unfinished(&services, cx)
            };
            unfinished.finish_on_quit(&services.bridge, cx);
        });
        let tab = SavedTab {
            connection: Some(world.connections[0].id),
            text: text.into(),
            ..SavedTab::new(TabKind::Console)
        };
        let (console, cx) =
            cx.add_window_view(|window, cx| Console::new(&tab, services, (window, cx)));
        console.update_in(cx, |console, window, cx| {
            console.run(Scope::Everything, (window, cx));
        });
        (console, cx)
    }

    #[gpui::test]
    fn quitting_waits_until_the_server_stopped_and_the_text_is_saved(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let (written, was_written) = std::sync::mpsc::channel();
        let save = async move {
            tokio::time::sleep(SLOW).await;
            written.send(()).unwrap();
            Ok(())
        };
        let (_console, cx) = run((&world, "linger"), save, cx);
        wait_until(cx, |_| world.database.sources() == ["linger"]);
        world.database.is_slow.send_replace(true);
        let database = Arc::clone(&world.database);
        let server = thread::spawn(move || {
            thread::sleep(SLOW);
            database.is_slow.send_replace(false);
        });
        TestAppContext::update(cx, App::shutdown);
        assert_eq!(*world.database.cancelled.lock().unwrap(), 1);
        assert_eq!(world.database.closed_tabs.lock().unwrap().len(), 1);
        assert_eq!(was_written.try_recv(), Ok(()));
        server.join().unwrap();
    }

    /// Nothing reads the results any more, and there are more than fit in between.
    #[gpui::test]
    fn quitting_does_not_wait_for_the_window_to_read_results(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        world.database.is_slow.send_replace(true);
        let (_console, cx) = run((&world, &"select 1;".repeat(100)), async { Ok(()) }, cx);
        cx.run_until_parked();
        world.database.is_slow.send_replace(false);
        // Until everything in between is full.
        thread::sleep(Duration::from_millis(200));
        assert!(!world.database.sources().is_empty());
        let started = Instant::now();
        TestAppContext::update(cx, App::shutdown);
        assert!(started.elapsed() < FOR_WORKERS);
        assert_eq!(world.database.closed_tabs.lock().unwrap().len(), 1);
    }

    #[gpui::test]
    fn quitting_stops_what_an_agent_runs(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let connection = world.connections[0].id;
        world.save_agent("helper", &[connection]);
        let services = world.services(cx);
        cx.update(|cx| unfinished(&services, cx).finish_on_quit(&services.bridge, cx));
        let client = world.broker.client(signed("helper"));
        let request = AgentRequest {
            connection,
            source: "wait".to_owned(),
            reason: "to see it stop".to_owned(),
            limits: Limits {
                rows: 1.try_into().unwrap(),
                bytes: None,
                time: Duration::from_secs(600),
            },
            answer_by: soon_enough(),
        };
        let _query = world
            .bridge()
            .run(async move { client.submit(request).await });
        let runs = async {
            while world.database.sources().is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        world
            .block_on(async { timeout(Duration::from_secs(60), runs).await })
            .unwrap();
        cx.quit();
        assert_eq!(*world.database.cancelled.lock().unwrap(), 1);
    }

    #[gpui::test]
    fn quitting_ends_a_sign_in_that_waits_for_the_browser(cx: &mut TestAppContext) {
        let world = World::new(&[]);
        let services = world.services(cx);
        cx.update(|cx| unfinished(&services, cx).finish_on_quit(&services.bridge, cx));
        let browser = OpenBrowser::default();
        let signing_in = (browser.sign_in())("reader".to_owned());
        let workers = services.workers.clone();
        let signing_in = async move { workers.until_quit(signing_in).await };
        let _signing_in = services.bridge.run(signing_in);
        assert_eq!(browser.waiting(), 1);
        cx.quit();
        assert_eq!(browser.waiting(), 0);
    }

    #[gpui::test]
    fn the_next_start_gets_the_layout_of_the_last_quit(cx: &mut TestAppContext) {
        let world = World::new(&[]);
        let services = world.services(cx);
        let settings = Settings::new(world.store.clone());
        let (sender, changes) = watch::channel(SavedLayout::default());
        cx.update(|cx| {
            let unfinished = Unfinished {
                window: saved_window::save_changes((settings, changes), &services.bridge, cx),
                ..unfinished(&services, cx)
            };
            unfinished.finish_on_quit(&services.bridge, cx);
        });
        let changed = SavedLayout {
            sidebar: SavedLayout::default().sidebar.resized(px(301.)),
            ..SavedLayout::default()
        };
        sender.send_replace(changed.clone());
        cx.quit();
        let saved = world.block_on(load_saved(&world.backend())).unwrap();
        assert_eq!(saved.window.unwrap(), changed);
    }

    #[gpui::test]
    fn quitting_does_not_leave_a_new_password_with_the_old_settings(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let services = world.services(cx);
        let saved = SavedConnections::new(world.saved().store, Arc::new(SlowSecrets::default()));
        let changed = Connection {
            name: "orders".to_owned(),
            sign_in: SignIn::Password,
            ..world.connections[0].clone()
        };
        let before = world.connections[0].clone();
        let id = changed.id;
        cx.update(|cx| {
            let unfinished = Unfinished {
                changes: saved.clone(),
                ..unfinished(&services, cx)
            };
            unfinished.finish_on_quit(&services.bridge, cx);
        });
        let change = saved.clone().update(EditedConnection {
            before,
            now: changed.clone(),
            password: Some("hunter2".into()),
        });
        let _change = services.bridge.run(saved.track(change));
        cx.quit();
        world.block_on(async {
            assert!(saved.secrets.get(id).await.unwrap().is_some());
            assert_eq!(saved.store.load(id).await.unwrap(), changed);
        });
    }
}
