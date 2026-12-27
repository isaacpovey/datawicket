use std::{sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Connection, EngineId, Environment, HostPort, Target},
    engine::Engine,
};
use datawicket_postgres::PostgresEngine;
use gpui::{AppContext, TestAppContext};
use gpui_component::{Root, WindowExt};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::{
    runtime::Runtime,
    sync::watch,
    time::{sleep, timeout},
};
use tokio_postgres::{Client, NoTls};

use crate::{
    actions,
    shell::{SavedLayout, SavedTab, Shell, TabKind},
    test_world::{FakeDatabase, World, connection, press_and_release, wait_until},
};

const MEMORY_BYTES: i64 = 256 * 1024 * 1024;
const CPU_NANOS: i64 = 1_000_000_000;
const START_TIME: Duration = Duration::from_secs(60);

/// How many server processes the app has, and how many of them sleep. The statement itself can be
/// hidden behind the cursor that reads its rows.
const PROCESSES: &str = "select count(*), count(*) filter (where wait_event = 'PgSleep') \
    from pg_stat_activity where application_name = 'DataWicket'";

pub struct Server {
    _container: ContainerAsync<GenericImage>,
    port: u16,
    watching: Client,
}

impl Server {
    pub async fn start(version: &str) -> Self {
        let container = GenericImage::new("postgres", version)
            .with_exposed_port(5432.tcp())
            .with_env_var("POSTGRES_USER", "shop")
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        Self {
            _container: container,
            port,
            watching: timeout(START_TIME, watch_server(port)).await.unwrap(),
        }
    }

    pub fn connection(&self) -> Connection {
        Connection {
            engine: EngineId("postgres".to_owned()),
            target: Target {
                hosts: vec![HostPort {
                    host: "127.0.0.1".to_owned(),
                    port: self.port,
                }],
                reader: None,
                discover_hosts: false,
                user: Some("shop".to_owned()),
                database: Some("shop".to_owned()),
                options: vec![],
            },
            ..connection(Environment::Development)
        }
    }

    pub async fn execute(&self, sql: &str) {
        self.watching.batch_execute(sql).await.unwrap();
    }

    /// The first column.
    pub async fn texts(&self, sql: &str) -> Vec<String> {
        let rows = self.watching.query(sql, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    pub async fn processes(&self) -> (i64, i64) {
        let row = self.watching.query_one(PROCESSES, &[]).await.unwrap();
        (row.get(0), row.get(1))
    }
}

/// The server that runs the setup scripts first does not listen on TCP, so whoever answers is
/// ready.
async fn watch_server(port: u16) -> Client {
    let address = format!("host=127.0.0.1 port={port} user=shop");
    loop {
        if let Ok((client, connection)) = tokio_postgres::connect(&address, NoTls).await {
            tokio::spawn(connection);
            return client;
        }
        sleep(Duration::from_millis(100)).await;
    }
}

fn closing_a_tab_ends_its_query(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    let processes = || runtime.block_on(server.processes());
    let engine: Arc<dyn Engine> = Arc::new(PostgresEngine::default());
    let world = World::with_engine(
        vec![server.connection()],
        (Arc::new(FakeDatabase::default()), engine),
    );
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let layout = watch::Sender::new(SavedLayout {
        tabs: vec![SavedTab {
            connection: Some(world.connections[0].id),
            text: "select pg_sleep(600)".into(),
            ..SavedTab::new(TabKind::Console)
        }],
        ..SavedLayout::default()
    });
    let saved = layout.subscribe();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| Shell::new((layout, services), window, cx));
        Root::new(shell, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("cmd-enter");
    // For labels, for the names to suggest, and for the tab.
    wait_until(cx, |_| processes() == (3, 1));

    cx.simulate_keystrokes("cmd-w");
    wait_until(cx, |cx| {
        cx.update(|window, cx| window.has_active_dialog(cx))
    });
    assert_eq!(processes(), (3, 1));
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    wait_until(cx, |_| processes() == (2, 0));
    assert!(saved.borrow().tabs.is_empty());
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn closing_a_tab_ends_its_query_on_postgres_14(cx: &mut TestAppContext) {
    closing_a_tab_ends_its_query("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn closing_a_tab_ends_its_query_on_postgres_18(cx: &mut TestAppContext) {
    closing_a_tab_ends_its_query("18", cx);
}
