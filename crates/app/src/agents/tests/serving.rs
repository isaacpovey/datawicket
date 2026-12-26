use std::{
    fs::{self, Permissions},
    io::Read,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    sync::Arc,
};

use datawicket_aws::AwsError;
use datawicket_core::engine::EngineError;
use datawicket_link::{DevelopmentLink, LinkError, LinkServer, TrustedBridge};
use datawicket_runtime::McpServer;
use gpui::{SharedString, SystemNotificationResponse};

use super::{
    sheet::{start_without_window, wait_for_windows, without_window},
    *,
};
use crate::{agents::serve, services::SignInToAws, test_world::OpenBrowser};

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
    needs_sign_in(&world, cx);
    press("Sign in", cx);
    cx.run_until_parked();
    assert_eq!(*world.database.signed_in_to.lock().unwrap(), ["reader"]);
    assert!(cx.windows().is_empty());
    wait_for_buttons(&[], cx);
}

/// Gives the click, to do it again later.
#[track_caller]
fn press(label: &str, cx: &TestAppContext) -> SystemNotificationResponse {
    let mut delivered = cx.delivered_system_notifications().into_iter();
    let click = delivered.find_map(|it| {
        let button = it.actions.into_iter().find(|it| it.label == label)?;
        Some(SystemNotificationResponse {
            tag: it.tag,
            action_id: Some(button.id),
        })
    });
    let click = click.unwrap();
    cx.simulate_system_notification_response(click.clone());
    click
}

/// The buttons of the notifications that are there.
#[track_caller]
fn wait_for_buttons(expected: &[&str], cx: &mut TestAppContext) {
    let buttons = |cx: &TestAppContext| -> Vec<_> {
        let delivered = cx.delivered_system_notifications().into_iter();
        let actions = delivered.flat_map(|it| it.actions);
        actions.map(|it| it.label.to_string()).collect()
    };
    for _ in 0..1_000 {
        cx.run_until_parked();
        if buttons(cx) == expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(buttons(cx), expected);
}

/// There is a notification, whose button starts `sign_in`.
fn offered(world: &World, (sign_in, cx): (SignInToAws, &mut TestAppContext)) -> Services {
    let services = Services {
        sign_in_to_aws: sign_in,
        ..world.services(cx)
    };
    start_without_window((world, &services), cx);
    needs_sign_in(world, cx);
    services
}

#[gpui::test]
fn a_sign_in_to_aws_for_an_agent_can_be_cancelled(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let browser = OpenBrowser::default();
    let _services = offered(&world, (browser.sign_in(), cx));
    press("Sign in", cx);
    wait_for_buttons(&["Cancel"], cx);
    assert_eq!(browser.waiting(), 1);
    press("Cancel", cx);
    wait_for_buttons(&[], cx);
    wait_for_commands((&browser, 0));
}

/// Until this many still run.
#[track_caller]
fn wait_for_commands((browser, count): (&OpenBrowser, usize)) {
    for _ in 0..1_000 {
        if browser.waiting() == count {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(browser.waiting(), count);
}

#[gpui::test]
fn a_failed_sign_in_to_aws_for_an_agent_is_offered_again(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let fails: SignInToAws =
        Arc::new(|profile| Box::pin(async { Err(AwsError::SignInFailed { profile }) }));
    let _services = offered(&world, (fails, cx));
    for shown in [3, 5] {
        press("Sign in", cx);
        wait_until_shown(shown, cx);
        wait_for_buttons(&["Sign in"], cx);
    }
}

#[track_caller]
fn wait_until_shown(times: usize, cx: &mut TestAppContext) {
    for _ in 0..1_000 {
        cx.run_until_parked();
        if cx.shown_system_notifications().len() == times {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(cx.shown_system_notifications().len(), times);
}

#[gpui::test]
fn a_sign_in_to_aws_that_ends_as_it_is_cancelled_says_nothing(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let (failed, has_failed) = std::sync::mpsc::channel();
    let fails: SignInToAws = Arc::new(move |profile| {
        let failed = failed.clone();
        Box::pin(async move {
            failed.send(()).unwrap();
            Err(AwsError::SignInFailed { profile })
        })
    });
    let _services = offered(&world, (fails, cx));
    press("Sign in", cx);
    has_failed.recv().unwrap();
    // Time for the answer to reach the app, which looks at it only when the test waits.
    std::thread::sleep(Duration::from_millis(50));
    press("Cancel", cx);
    cx.run_until_parked();
    assert!(cx.delivered_system_notifications().is_empty());
}

#[gpui::test]
fn an_agent_that_tries_again_does_not_replace_the_way_to_cancel(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let browser = OpenBrowser::default();
    let services = offered(&world, (browser.sign_in(), cx));
    press("Sign in", cx);
    try_again(&world, &services);
    // Time for it to reach the app.
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    wait_for_buttons(&["Cancel"], cx);
}

/// Late enough for the broker to announce it.
fn try_again(world: &World, services: &Services) {
    world.clock.move_on(time::Duration::minutes(11));
    let mut expired = services.broker.expired_sessions();
    let client = world.broker.client(signed("helper"));
    let catalog = client.catalog((world.connections[0].id, soon_enough()));
    assert!(world.block_on(catalog).is_err());
    world.block_on(expired.recv()).unwrap();
}

#[gpui::test]
fn a_button_that_was_replaced_does_nothing(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let browser = OpenBrowser::default();
    let services = offered(&world, (browser.sign_in(), cx));
    let first_offer = press("Sign in", cx);
    wait_for_buttons(&["Cancel"], cx);
    cx.simulate_system_notification_response(first_offer.clone());
    cx.run_until_parked();
    assert_eq!(cx.shown_system_notifications().len(), 2);
    let first_cancel = press("Cancel", cx);
    wait_for_buttons(&[], cx);

    try_again(&world, &services);
    wait_for_buttons(&["Sign in"], cx);
    press("Sign in", cx);
    wait_for_buttons(&["Cancel"], cx);
    for gone in [first_offer, first_cancel] {
        cx.simulate_system_notification_response(gone);
        cx.run_until_parked();
    }
    wait_for_buttons(&["Cancel"], cx);
    wait_for_commands((&browser, 1));
}

#[gpui::test]
fn an_agent_that_tries_again_does_not_hide_why_the_sign_in_failed(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let fails: SignInToAws =
        Arc::new(|profile| Box::pin(async { Err(AwsError::SignInFailed { profile }) }));
    let services = offered(&world, (fails, cx));
    press("Sign in", cx);
    wait_until_shown(3, cx);
    let error = AwsError::SignInFailed {
        profile: "reader".to_owned(),
    };
    let reason = crate::console::sentence(&error.to_string());
    try_again(&world, &services);
    wait_until_shown(4, cx);
    let shown = cx.delivered_system_notifications();
    assert!(shown[0].body.contains(&reason));
    assert!(shown[0].title.contains("needs you"));
}

#[gpui::test]
fn quitting_takes_the_offer_to_sign_in_along(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let _services = without_window(&world, cx);
    needs_sign_in(&world, cx);
    cx.quit();
    assert!(cx.delivered_system_notifications().is_empty());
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
