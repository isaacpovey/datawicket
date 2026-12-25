use std::{
    fs::{self, Permissions},
    io::Read,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    sync::Arc,
};

use datawicket_core::engine::EngineError;
use datawicket_link::{DevelopmentLink, LinkError, LinkServer, TrustedBridge};
use datawicket_runtime::McpServer;
use gpui::{SharedString, SystemNotificationResponse};

use super::{
    sheet::{wait_for_windows, without_window},
    *,
};
use crate::agents::serve;

fn link(world: &World) -> Result<LinkServer, LinkError> {
    let only_ours = Permissions::from_mode(0o700);
    fs::set_permissions(world.folder.path(), only_ours).unwrap();
    let link = DevelopmentLink {
        folder: world.folder.path(),
        trusted: TrustedBridge::AtPath("/nobody/is/here".into()),
    };
    world.block_on(async { LinkServer::bind_for_development(link) })
}

fn server(world: &World) -> McpServer {
    let backend = world.backend();
    McpServer {
        broker: backend.broker,
        engines: backend.engines,
    }
}

#[test]
fn agents_can_connect_until_the_app_quits() {
    let world = World::new(&[]);
    let (serving, reachable) = serve((link(&world), server(&world)), &world.bridge());
    assert!(reachable.is_ok());
    let socket = world.folder.path().join("datawicket.sock");
    let mut agent = UnixStream::connect(&socket).unwrap();
    world.block_on(serving.unwrap().finish());
    assert!(matches!(agent.read(&mut [0]), Ok(0) | Err(_)));
    assert!(UnixStream::connect(&socket).is_err());
}

#[gpui::test]
fn the_page_says_when_agents_cannot_connect(cx: &mut TestAppContext) {
    let world = World::new(&[]);
    let _other_copy = link(&world).unwrap();
    let (serving, reachable) = serve((link(&world), server(&world)), &world.bridge());
    assert!(serving.is_none());
    assert!(matches!(
        reachable.as_ref().map_err(Arc::as_ref),
        Err(LinkError::AnotherCopy)
    ));

    prepare(cx);
    let services = Services {
        reachable,
        ..world.services(cx)
    };
    let (_, cx) = show_page(&services, cx);
    assert!(cx.debug_bounds("cannot connect").is_some());
}

#[gpui::test]
fn the_page_says_nothing_when_they_can(cx: &mut TestAppContext) {
    let world = World::new(&[]);
    let (_, _, cx) = open_page(&world, cx);
    assert!(cx.debug_bounds("cannot connect").is_none());
}

/// Until the notification is there.
fn needs_sign_in(world: &World, cx: &mut TestAppContext) -> SharedString {
    let agent = world.save_agent("helper", &[world.connections[0].id]);
    let refuses = EngineError::AwsSessionExpired {
        profile: "reader".to_owned(),
    };
    *world.database.refuses.lock().unwrap() = Some(refuses);
    let client = world.broker.client(signed("helper"));
    let catalog = client.catalog((world.connections[0].id, soon_enough()));
    assert!(world.block_on(catalog).is_err());
    assert_eq!(world.sees(agent).len(), 1);
    for _ in 0..1_000 {
        cx.run_until_parked();
        if let [shown] = &*cx.shown_system_notifications() {
            assert_eq!(shown.actions.len(), 1);
            assert!(shown.title.contains("reader"));
            return shown.tag.clone();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("there is no notification");
}

#[gpui::test]
fn the_button_of_the_notification_signs_in_to_aws(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let _services = without_window(&world, cx);
    let tag = needs_sign_in(&world, cx);
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: Some("sign-in".into()),
    });
    cx.run_until_parked();
    assert_eq!(*world.database.signed_in_to.lock().unwrap(), ["reader"]);
    assert!(cx.windows().is_empty());
}

#[gpui::test]
fn a_click_beside_the_button_only_opens_the_app(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let _services = without_window(&world, cx);
    let tag = needs_sign_in(&world, cx);
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    wait_for_windows(1, cx);
    assert!(world.database.signed_in_to.lock().unwrap().is_empty());
}
