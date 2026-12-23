use std::time::Duration;

use datawicket_runtime::Connections;
use datawicket_store::StoreError;
use gpui::App;
use tokio::time::timeout;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::{alert, bridge::Bridge, console::Workers, error::AppError};

/// Cancelling on a server and removing a file that is half written take a moment.
const FOR_WORKERS: Duration = Duration::from_secs(3);
const FOR_CONNECTIONS: Duration = Duration::from_secs(2);

/// What still has to happen after somebody quit.
pub struct Unfinished {
    pub workers: Workers,
    pub connections: Connections,
    pub saving: Saving,
}

pub struct Saving {
    pub finish: CancellationToken,
    /// The error of the last save.
    pub saved: AbortOnDropHandle<Result<(), StoreError>>,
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
                alert::show_while_quitting(&AppError::TabsNotSaved(error), cx);
            }
            async {}
        })
        .detach();
    }

    async fn finish(self) -> Result<(), StoreError> {
        let Self {
            workers,
            connections,
            saving,
        } = self;
        saving.finish.cancel();
        let disconnect = async {
            // Whatever takes longer ends with the process, and tunnels must not stay behind.
            timeout(FOR_WORKERS, workers.shut_down())
                .await
                .unwrap_or(());
            timeout(FOR_CONNECTIONS, connections.shut_down())
                .await
                .unwrap_or(());
        };
        let save = timeout(FOR_WORKERS + FOR_CONNECTIONS, saving.saved);
        let (saved, ()) = tokio::join!(save, disconnect);
        // A save that hangs or panicked has no error to show.
        saved.unwrap_or(Ok(Ok(()))).unwrap_or(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread, time::Instant};

    use datawicket_core::connection::Environment;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        console::{Console, Scope},
        shell::{SavedTab, TabKind},
        test_world::{World, wait_until},
    };

    /// Longer than GPUI waits by itself.
    const SLOW: Duration = Duration::from_millis(600);

    /// Runs the text in a tab. Quitting waits for `saved` too.
    fn run<'a>(
        (world, text): (&World, &str),
        saved: impl Future<Output = Result<(), StoreError>> + Send + 'static,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Console>, &'a mut VisualTestContext) {
        cx.update(|cx| datawicket_ui::init(cx).unwrap());
        let services = world.services(cx);
        let unfinished = Unfinished {
            workers: services.workers.clone(),
            connections: services.connections.clone(),
            saving: Saving {
                finish: CancellationToken::new(),
                saved: services.bridge.run(saved),
            },
        };
        cx.update(|cx| unfinished.finish_on_quit(&services.bridge, cx));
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
}
