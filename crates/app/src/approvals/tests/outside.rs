use datawicket_runtime::Outcome;
use gpui::{Modifiers, SharedString, SystemNotificationResponse};
use tokio::sync::watch;

use super::*;
use crate::{
    approvals::{follow_without_main_window, outside::shown_alone, tagged, who_waits},
    main_window,
    shell::SavedLayout,
};

fn without_window(world: &World, cx: &mut TestAppContext) -> Services {
    world.has_said_that_it_keeps_running();
    first_start(world, cx)
}

fn first_start(world: &World, cx: &mut TestAppContext) -> Services {
    prepare(cx);
    cx.update(|cx| cx.set_app_identity("com.example.datawicket", "DataWicket"));
    let services = world.services(cx);
    cx.update(|cx| {
        let layout = watch::Sender::new(SavedLayout::default());
        main_window::init(layout, services.clone(), cx);
        follow_without_main_window(services.clone(), cx);
    });
    services
}

/// [`wait_until`] needs a window.
#[track_caller]
fn wait_for(cx: &mut TestAppContext, mut is_true: impl FnMut(&mut TestAppContext) -> bool) {
    for _ in 0..1_000 {
        cx.run_until_parked();
        if is_true(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("it never happened");
}

fn wait_for_notifications(count: usize, cx: &mut TestAppContext) -> Vec<SharedString> {
    wait_for(cx, |cx| cx.shown_system_notifications().len() == count);
    let shown = cx.shown_system_notifications();
    shown.iter().map(|it| it.tag.clone()).collect()
}

fn click(tag: &SharedString, cx: &mut TestAppContext) {
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: tag.clone(),
        action_id: None,
    });
    cx.run_until_parked();
}

fn close_main_window(cx: &mut TestAppContext) {
    let window = cx.update(|cx| cx.active_window()).unwrap();
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
}

fn small_window(cx: &mut TestAppContext) -> (Entity<Request>, &mut VisualTestContext) {
    wait_for(cx, |cx| cx.windows().len() == 1);
    let window = cx.windows()[0];
    let request = cx.update_window(window, |root, _, cx| shown_alone(root, cx));
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    (request.unwrap().unwrap(), cx)
}

#[gpui::test]
fn a_click_on_the_notification_opens_a_window_that_can_approve(cx: &mut TestAppContext) {
    let world = staging();
    let services = without_window(&world, cx);
    let run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    let notification = &cx.shown_system_notifications()[0];
    assert_eq!(notification.title, "“helper” needs approval");
    assert_eq!(notification.body, "Update rows in orders on shop");
    // It never comes up by itself.
    assert!(cx.windows().is_empty());
    let menu = cx.update(|cx| tagged(&services, cx));
    let label = "“helper”: Update rows in orders on shop".to_owned();
    assert_eq!(menu, [(tags[0].to_string(), label)]);
    let who = services
        .waiting
        .read_with(cx, |waiting, _| who_waits(waiting));
    assert_eq!(who.as_deref(), Some("“helper” is waiting for you"));

    click(&tags[0], cx);
    let (request, window) = small_window(cx);
    wait_until(window, |cx| has_seen_the_end(&request, cx));
    window.simulate_keystrokes("cmd-enter");
    assert_eq!(waiting(&services, window).len(), 1);
    look_at_it(window);
    window.simulate_keystrokes("cmd-enter");
    let outcome = world.block_on(run).unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    wait_until(window, |cx| is_ended(&request, cx));
    assert_eq!(window.dismissed_system_notifications(), tags);
    assert_eq!(window.windows().len(), 1);
}

#[gpui::test]
fn keys_work_after_a_click_on_a_button(cx: &mut TestAppContext) {
    let world = staging();
    without_window(&world, cx);
    let _run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    click(&tags[0], cx);
    let (request, window) = small_window(cx);
    wait_until(window, |cx| has_seen_the_end(&request, cx));
    look_at_it(window);
    let button = window.debug_bounds("run once").unwrap();
    window.simulate_click(button.center(), Modifiers::none());
    wait_until(window, |cx| is_ended(&request, cx));
    window.simulate_keystrokes("cmd-w");
    assert!(window.windows().is_empty());
}

#[gpui::test]
fn a_closed_small_window_can_be_opened_again(cx: &mut TestAppContext) {
    let world = staging();
    let services = without_window(&world, cx);
    let _run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    click(&tags[0], cx);
    let (_, window) = small_window(cx);
    window.simulate_keystrokes("cmd-w");
    wait_for(cx, |cx| cx.windows().is_empty());
    let left = services.waiting.read_with(cx, |it, _| it.questions().len());
    assert_eq!(left, 1);
    assert!(cx.dismissed_system_notifications().is_empty());
    click(&tags[0], cx);
    small_window(cx);
}

#[gpui::test]
fn the_window_shows_the_question_that_was_clicked_last(cx: &mut TestAppContext) {
    let world = staging();
    let services = without_window(&world, cx);
    let _first = world.helper_runs("update orders");
    wait_for_notifications(1, cx);
    let _second = world.helper_runs("update carts");
    let tags = wait_for_notifications(2, cx);
    click(&tags[0], cx);
    small_window(cx);
    click(&tags[1], cx);
    let (request, window) = small_window(cx);
    let shown = request.read_with(window, |request, _| request.id());
    assert_eq!(shown, waiting(&services, window)[1]);
    window.simulate_keystrokes("cmd-enter");
    look_at_it(window);
    assert_eq!(waiting(&services, window).len(), 2);
}

#[gpui::test]
fn a_question_that_is_gone_takes_its_notification_along(cx: &mut TestAppContext) {
    let world = staging();
    without_window(&world, cx);
    let run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    world.clock.move_on(time::Duration::minutes(11));
    world.save_agent("other", &[]);
    let outcome = world.block_on(run).unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Expired { .. }), "{outcome:?}");
    wait_for(cx, |cx| cx.dismissed_system_notifications() == tags);
    let _run = world.helper_runs("update carts");
    wait_for(cx, |cx| cx.shown_system_notifications().len() == 2);
    // macOS can keep one for longer than the app runs.
    for tag in [&tags[0], &"approval-1".into()] {
        click(tag, cx);
        assert!(cx.windows().is_empty());
    }
}

#[gpui::test]
fn quitting_takes_the_notifications_along(cx: &mut TestAppContext) {
    let world = staging();
    without_window(&world, cx);
    let _run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    cx.quit();
    assert_eq!(cx.dismissed_system_notifications(), tags);
}

#[gpui::test]
fn what_waits_when_the_main_window_closes_gets_a_notification(cx: &mut TestAppContext) {
    let world = staging();
    let services = without_window(&world, cx);
    cx.update(main_window::open);
    wait_for(cx, |cx| cx.update(|cx| main_window::is_in_front(cx)));
    let _run = world.helper_runs("update orders");
    wait_for(cx, |cx| {
        services
            .waiting
            .read_with(cx, |it, _| it.questions().len() == 1)
    });
    assert!(cx.shown_system_notifications().is_empty());
    close_main_window(cx);
    wait_for_notifications(1, cx);
}

#[gpui::test]
fn it_is_said_once_that_the_app_keeps_running(cx: &mut TestAppContext) {
    let world = staging();
    first_start(&world, cx);
    for said in [1, 0] {
        cx.update(main_window::open);
        wait_for(cx, |cx| cx.update(|cx| main_window::is_in_front(cx)));
        close_main_window(cx);
        wait_for(cx, |cx| cx.windows().len() == said);
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), said);
        if let [notice] = cx.windows()[..] {
            // They were for the window that was there before.
            cx.simulate_keystrokes(notice, "enter space cmd-w");
            assert_eq!(cx.windows().len(), 1);
            cx.executor().advance_clock(A_WHILE);
            cx.simulate_keystrokes(notice, "cmd-w");
        }
        assert!(cx.windows().is_empty());
    }
}

#[gpui::test]
fn a_small_window_that_closes_last_says_that_the_app_keeps_running(cx: &mut TestAppContext) {
    let world = staging();
    first_start(&world, cx);
    let _run = world.helper_runs("update orders");
    let tags = wait_for_notifications(1, cx);
    click(&tags[0], cx);
    let (_, window) = small_window(cx);
    let small = window.windows()[0];
    window.simulate_keystrokes("cmd-w");
    wait_for(
        cx,
        |cx| matches!(cx.windows()[..], [notice] if notice.window_id() != small.window_id()),
    );
}
