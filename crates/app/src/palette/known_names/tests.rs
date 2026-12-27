use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::Environment,
};
use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
use tokio::sync::OwnedSemaphorePermit;

use super::*;
use crate::{
    actions, main_window,
    services::Services,
    shell::SavedLayout,
    test_world::{World, wait_until},
};

/// "shop" with "orders" from the last time, in an app that started without a window.
fn in_background(cx: &mut TestAppContext) -> (World, Services, ConnectionId) {
    let world = World::new(&[Environment::Development]);
    world.has_said_that_it_keeps_running();
    let shop = world.connections[0].id;
    world.block_on(save(&world, (shop, "orders")));
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    cx.update(|cx| {
        let layout = watch::Sender::new(SavedLayout::default());
        main_window::init(layout, services.clone(), cx);
    });
    (world, services, shop)
}

async fn save(world: &World, (connection, table): (ConnectionId, &str)) {
    let catalog = Catalog {
        connection,
        objects: vec![object(table)],
        fetched_at: OffsetDateTime::UNIX_EPOCH,
    };
    Catalogs::new(world.store.clone())
        .save(catalog)
        .await
        .unwrap();
}

fn object(table: &str) -> SavedObject {
    SavedObject {
        object: ObjectRef {
            kind: ObjectKind::Table,
            path: ["shop", "public", table].map(str::to_owned).to_vec(),
        },
        fields: vec![],
    }
}

/// In the window that the app itself opens.
#[track_caller]
fn open_until_known(
    (services, shop): (&Services, ConnectionId),
    cx: &mut TestAppContext,
) -> AnyWindowHandle {
    cx.update(main_window::open);
    cx.run_until_parked();
    let window = cx.windows()[0];
    let shown = VisualTestContext::from_window(window, cx).into_mut();
    wait_until(shown, |cx| is_known((services, shop), cx));
    window
}

#[track_caller]
fn wait_for(cx: &mut TestAppContext, is_done: impl Fn(&TestAppContext) -> bool) {
    let tries = (0..1_000).find(|_| {
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
        is_done(cx)
    });
    assert!(tries.is_some());
}

impl KnownNames {
    /// Nothing more is read from the store until it is dropped.
    pub fn hold_reading(&self) -> OwnedSemaphorePermit {
        let reading = Arc::clone(&self.source.reading);
        reading.try_acquire_owned().unwrap()
    }
}

fn is_known((services, shop): (&Services, ConnectionId), cx: &TestAppContext) -> bool {
    services
        .names
        .read_with(cx, |names, _| names.of(shop).is_some())
}

#[gpui::test]
fn names_are_in_memory_only_while_the_main_window_is_open(cx: &mut TestAppContext) {
    let (_world, services, shop) = in_background(cx);
    for _ in 0..2 {
        assert!(!is_known((&services, shop), cx));
        let window = open_until_known((&services, shop), cx);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
    assert!(!is_known((&services, shop), cx));
}

#[gpui::test]
fn names_that_come_without_a_window_are_saved_for_the_next(cx: &mut TestAppContext) {
    let (world, services, shop) = in_background(cx);
    let catalogs = Catalogs::new(world.store.clone());
    world.block_on(catalogs.forget(shop)).unwrap();
    *world.database.names.lock().unwrap() = Some(CompletionData::default());
    world
        .block_on(services.connections.open(person(shop)))
        .unwrap();
    let is_saved = || world.block_on(catalogs.load(shop)).unwrap().is_some();
    let tries = (0..1_000).find(|_| {
        std::thread::sleep(Duration::from_millis(5));
        is_saved()
    });
    assert!(tries.is_some());
    cx.run_until_parked();
    assert!(!is_known((&services, shop), cx));
    open_until_known((&services, shop), cx);
}

#[gpui::test]
fn names_of_the_place_before_are_not_read_while_they_are_being_forgotten(cx: &mut TestAppContext) {
    let (world, services, shop) = in_background(cx);
    services.names.update(cx, |names, cx| {
        let followed = names.follows.get_mut(&shop).unwrap();
        followed.connection.writer.target.database = Some("archive".to_owned());
        names.follow(&services.known, cx);
        names.load(cx);
        assert!(!names.is_reading());
    });

    *world.database.names.lock().unwrap() = Some(CompletionData::default());
    let opening = services.connections.open(person(shop));
    world.block_on(opening).unwrap();
    wait_for(cx, |cx| is_known((&services, shop), cx));
    services.names.update(cx, |names, cx| {
        names.load(cx);
        assert!(names.is_reading(), "it has its own by now");
    });
}

#[gpui::test]
fn reading_is_over_also_when_there_is_nothing_or_it_fails(cx: &mut TestAppContext) {
    let (world, services, shop) = in_background(cx);
    for change in [
        "update catalogs set objects = 'broken'",
        "delete from catalogs",
    ] {
        world.change_outside(change);
        services.names.update(cx, |names, cx| {
            names.load(cx);
            assert!(names.is_reading());
        });
        wait_for(cx, |cx| {
            services.names.read_with(cx, |names, _| !names.is_reading())
        });
        assert!(!is_known((&services, shop), cx));
    }
}

#[gpui::test]
fn a_window_that_closes_does_not_wait_until_the_names_are_freed(cx: &mut TestAppContext) {
    let (_world, services, shop) = in_background(cx);
    services.names.update(cx, |names, cx| names.load(cx));
    wait_for(cx, |cx| is_known((&services, shop), cx));
    let left = services.names.update(cx, |names, cx| {
        let left = Arc::downgrade(&names.of(shop).unwrap());
        names.let_go(cx);
        left
    });
    assert!(left.upgrade().is_some());
    cx.run_until_parked();
    assert!(left.upgrade().is_none());
}

#[gpui::test]
fn names_from_the_store_do_not_replace_newer_ones(cx: &mut TestAppContext) {
    let (_world, services, shop) = in_background(cx);
    services.names.update(cx, |names, cx| {
        names.names = Some(BTreeMap::new());
        names.take((shop, Update::Kept(Names::default())), cx);
        let newer = names.of(shop).unwrap();
        names.finish_reading((shop, Some(Names::default())), cx);
        assert!(Arc::ptr_eq(&names.of(shop).unwrap(), &newer));
    });
}

#[gpui::test]
fn moving_a_saved_reader_forgets_the_writers_catalog(cx: &mut TestAppContext) {
    use datawicket_core::connection::{Reader, ReaderSource};

    let mut writer = crate::test_world::connection(Environment::Development);
    let mut reader = crate::test_world::connection(Environment::Development);
    let id = writer.id;
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader.id),
        fallback: false,
    });
    let world = World::of(vec![writer, reader.clone()]);
    world.block_on(save(&world, (id, "orders")));
    let services = world.services(cx);
    services.names.update(cx, |names, cx| names.load(cx));
    wait_for(cx, |cx| is_known((&services, id), cx));
    reader.name = "new name".to_owned();
    reader.read_only = true;
    world.save(reader.clone());
    wait_for(cx, |cx| {
        services.known.read_with(cx, |known, _| {
            known.find(reader.id).unwrap().saved.name == reader.name
        })
    });
    assert!(is_known((&services, id), cx));
    reader.target.hosts[0].host = "other".to_owned();
    world.save(reader);
    wait_for(cx, |cx| !is_known((&services, id), cx));
    let catalogs = Catalogs::new(world.store.clone());
    wait_for(cx, |_| world.block_on(catalogs.load(id)).unwrap().is_none());
}

#[gpui::test]
fn access_and_transport_settings_preserve_the_offline_catalog(cx: &mut TestAppContext) {
    use datawicket_core::connection::{Connection, SignIn, Tls};

    let (world, services, shop) = in_background(cx);
    services.names.update(cx, |names, cx| names.load(cx));
    wait_for(cx, |cx| is_known((&services, shop), cx));
    let mut saved = world.connections[0].clone();
    let catalogs = Catalogs::new(world.store.clone());
    let changes: [fn(&mut Connection); 4] = [
        |it| it.read_only = true,
        |it| it.environment = Environment::Staging,
        |it| it.sign_in = SignIn::Password,
        |it| {
            it.tls = Tls::Verified {
                root_certificate: None,
            }
        },
    ];
    for change in changes {
        change(&mut saved);
        world.save(saved.clone());
        wait_for(cx, |cx| {
            services.known.read_with(cx, |known, _| {
                known
                    .find(shop)
                    .unwrap()
                    .saved
                    .is_same_apart_from_its_place(&saved)
            })
        });
        assert!(is_known((&services, shop), cx));
        assert!(world.block_on(catalogs.load(shop)).unwrap().is_some());
    }
}
