use datawicket_core::connection::{Connection, ConnectionId};
use gpui::{
    InputEvent, Modifiers, MouseDownEvent, MouseUpEvent, SystemNotificationResponse, point,
};
use gpui_component::WindowExt;
use tokio::sync::watch;

use super::*;
use crate::{
    agents::{Asking, MainWindowSheet, show_without_main_window},
    main_window,
    shell::SavedLayout,
    test_world::{
        press_and_release,
        programs::Program,
        screen_reader::{pointed_at, said},
        wait_until,
    },
};

struct Empty(#[expect(dead_code, reason = "it only has to live")] Entity<MainWindowSheet>);

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) fn open_window<'a>(
    world: &World,
    cx: &'a mut TestAppContext,
) -> (Services, &'a mut VisualTestContext) {
    prepare(cx);
    let services = world.services(cx);
    let shown = services.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let sheet = cx.new(|cx| MainWindowSheet::new(shown, (window, cx)));
        let empty = cx.new(|_| Empty(sheet));
        Root::new(empty, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    (services, cx)
}

pub(super) fn has_sheet(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

pub(super) fn wait_for_sheet(cx: &mut VisualTestContext) {
    wait_until(cx, has_sheet);
}

pub(super) fn look_at_it(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(A_WHILE);
    cx.run_until_parked();
}

pub(super) fn click(button: &'static str, cx: &mut VisualTestContext) {
    let button = cx.debug_bounds(button).unwrap();
    cx.simulate_click(button.center(), Modifiers::none());
}

fn allow(cx: &mut VisualTestContext) {
    look_at_it(cx);
    click("Allow", cx);
}

/// What a program sees that was let in.
fn seen_by(program: Program, world: &World) -> Vec<ConnectionId> {
    let seen = world.block_on(program).unwrap().unwrap();
    seen.iter().map(|it| it.connection.id).collect()
}

#[track_caller]
fn assert_no_answer(world: &World, (services, cx): (&Services, &mut VisualTestContext)) {
    cx.run_until_parked();
    world.block_on(services.saved.finish());
    cx.run_until_parked();
    assert!(has_sheet(cx));
    assert!(world.access().agents.is_empty());
}

#[gpui::test]
fn allowing_shows_development_and_nothing_else(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    allow(cx);
    assert_eq!(seen_by(program, &world), [world.connections[0].id]);
    wait_until(cx, |cx| !has_sheet(cx));
}

#[gpui::test]
fn a_statement_that_is_typed_and_run_does_not_allow(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_sheet(cx);
    for letter in ["s", "e", "l", "e", "c", "t", "space", "1"] {
        cx.executor().advance_clock(Duration::from_millis(80));
        press_and_release(cx, letter);
    }
    press_and_release(cx, "cmd-enter");
    assert_no_answer(&world, (&services, cx));
    look_at_it(cx);
    press_and_release(cx, "cmd-enter");
    assert_no_answer(&world, (&services, cx));
}

/// Also when the keyboard would have gone to a button by the time they pause.
#[gpui::test]
fn typing_on_after_a_pause_does_not_allow(cx: &mut TestAppContext) {
    for key in ["cmd-enter", "enter", "space"] {
        let world = all_environments();
        let (services, cx) = open_window(&world, cx);
        let _program = world.program(signed("helper"));
        wait_for_sheet(cx);
        for letter in ["s", "tab", "tab", "tab", "tab"] {
            press_and_release(cx, letter);
        }
        look_at_it(cx);
        press_and_release(cx, key);
        assert_no_answer(&world, (&services, cx));
    }
}

#[gpui::test]
fn a_click_that_came_too_early_makes_the_next_one_wait(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    press_and_release(cx, "a");
    cx.executor().advance_clock(Duration::from_millis(450));
    click("Allow", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    click("Allow", cx);
    assert_no_answer(&world, (&services, cx));
    allow(cx);
    assert_eq!(seen_by(program, &world), [world.connections[0].id]);
}

#[gpui::test]
fn a_click_beside_the_buttons_makes_the_next_one_wait(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    let beside = cx.debug_bounds("Allow").unwrap().origin - point(px(0.), px(20.));
    cx.simulate_click(beside, Modifiers::none());
    click("Allow", cx);
    assert_no_answer(&world, (&services, cx));
}

const TO_ALLOW: [&str; 5] = ["tab", "tab", "tab", "tab", "enter"];

#[gpui::test]
fn the_keyboard_allows_only_with_a_pause_before(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    for key in TO_ALLOW {
        press_and_release(cx, key);
    }
    assert_no_answer(&world, (&services, cx));
    // Allow has the keyboard now.
    look_at_it(cx);
    press_and_release(cx, "enter");
    assert_eq!(seen_by(program, &world), [world.connections[0].id]);
}

#[gpui::test]
fn a_click_for_what_was_there_before_does_not_allow(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let first = world.program(signed("first"));
    wait_for_sheet(cx);
    look_at_it(cx);
    drop(first);
    // Until the broker knows that it left, both could be waiting, in either order.
    wait_until(cx, |cx| !has_sheet(cx));
    let _second = world.program(signed("second"));
    let is_second = |cx: &mut VisualTestContext| {
        services.asking.read_with(cx, |asking, _| {
            asking
                .waiting()
                .is_some_and(|it| it.caller.name == "second")
        })
    };
    wait_until(cx, is_second);
    click("Allow", cx);
    assert_no_answer(&world, (&services, cx));
    allow(cx);
    wait_until(cx, |_| world.access().agents.len() == 1);
    assert_eq!(world.access().agents[0].name, "second");
}

#[gpui::test]
fn no_key_alone_allows(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let _program = world.program(unverified("helper"));
    wait_for_sheet(cx);
    for key in ["cmd-enter", "enter", "space"] {
        look_at_it(cx);
        press_and_release(cx, key);
    }
    assert_no_answer(&world, (&services, cx));
}

#[gpui::test]
fn escape_is_no_answer(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    cx.simulate_keystrokes("escape");
    wait_until(cx, |cx| !has_sheet(cx));
    assert!(
        services
            .asking
            .read_with(cx, |asking, _| asking.waiting().is_some())
    );
    assert!(world.access().agents.is_empty());

    services
        .asking
        .update(cx, |asking, cx| asking.show_again(cx));
    wait_for_sheet(cx);
}

#[gpui::test]
fn a_connection_that_changes_meanwhile_is_not_allowed(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    let development = world.connections[0].clone();
    world.save(Connection {
        environment: Environment::Production,
        ..development.clone()
    });
    wait_until(cx, |cx| {
        services.known.read_with(cx, |known, _| {
            known.find(development.id).unwrap().environment == Environment::Production
        })
    });
    allow(cx);
    assert!(seen_by(program, &world).is_empty());
}

#[gpui::test]
fn an_answer_for_what_was_not_on_the_screen_is_not_saved(cx: &mut TestAppContext) {
    let world = all_environments();
    let (services, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    world.save(Connection {
        environment: Environment::Production,
        ..world.connections[0].clone()
    });
    click_at_once("Allow", cx);
    assert_no_answer(&world, (&services, cx));

    let ticked = |cx: &mut VisualTestContext| {
        services.asking.read_with(cx, |asking, _| {
            let question = asking.waiting().unwrap().id;
            asking.ticked(question).unwrap().len()
        })
    };
    wait_until(cx, |cx| ticked(cx) == 0);
    allow(cx);
    assert!(seen_by(program, &world).is_empty());
}

/// Before the window hears of anything new.
fn click_at_once(button: &'static str, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds(button).unwrap().center();
    let down = MouseDownEvent {
        position,
        click_count: 1,
        ..MouseDownEvent::default()
    };
    let up = MouseUpEvent {
        position,
        click_count: 1,
        ..MouseUpEvent::default()
    };
    cx.update(|window, cx| {
        window.dispatch_event(down.to_platform_input(), cx);
        window.dispatch_event(up.to_platform_input(), cx);
    });
}

#[gpui::test]
fn the_keyboard_ticks_and_unticks(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    // Development first, then staging.
    cx.simulate_keystrokes("tab space down space");
    allow(cx);
    assert_eq!(seen_by(program, &world), [world.connections[1].id]);
}

#[gpui::test]
fn ticks_in_quick_succession_all_count(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    let first = cx.debug_bounds("ticks").unwrap().origin + point(px(40.), px(19.));
    for row in [0., 1., 2.] {
        cx.simulate_click(first + point(px(0.), px(38. * row)), Modifiers::none());
        cx.executor().advance_clock(Duration::from_millis(100));
    }
    allow(cx);
    let all_but_development = world.connections[1..].iter().map(|it| it.id);
    let seen = BTreeSet::from_iter(seen_by(program, &world));
    assert_eq!(seen, all_but_development.collect());
}

#[gpui::test]
fn nothing_can_be_ticked_before_the_person_looked(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_sheet(cx);
    cx.simulate_keystrokes("tab space");
    let first = cx.debug_bounds("ticks").unwrap().origin + point(px(40.), px(19.));
    cx.simulate_click(first, Modifiers::none());
    allow(cx);
    assert_eq!(seen_by(program, &world), [world.connections[0].id]);
}

pub(super) fn without_window(world: &World, cx: &mut TestAppContext) -> Services {
    let services = world.services(cx);
    start_without_window((world, &services), cx);
    services
}

pub(super) fn start_without_window(
    (world, services): (&World, &Services),
    cx: &mut TestAppContext,
) {
    prepare(cx);
    cx.update(|cx| cx.set_app_identity("com.example.datawicket", "DataWicket"));
    world.has_said_that_it_keeps_running();
    cx.update(|cx| {
        let layout = watch::Sender::new(SavedLayout::default());
        main_window::init(layout, services.clone(), cx);
        show_without_main_window(services.clone(), cx);
    });
}

/// [`wait_until`] needs a window.
#[track_caller]
fn wait_without_window(cx: &mut TestAppContext, is_true: impl Fn(&mut TestAppContext) -> bool) {
    for _ in 0..1_000 {
        cx.run_until_parked();
        if is_true(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "it never happened, and there are {} windows",
        cx.windows().len()
    );
}

#[track_caller]
pub(super) fn wait_for_windows(count: usize, cx: &mut TestAppContext) {
    wait_without_window(cx, |cx| cx.windows().len() == count);
}

#[gpui::test]
fn without_a_window_it_notifies_and_opens_its_own(cx: &mut TestAppContext) {
    let world = all_environments();
    let services = without_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_windows(1, cx);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1);

    drop(program);
    wait_for_windows(0, cx);
    assert_eq!(cx.dismissed_system_notifications(), [shown[0].tag.clone()]);
    assert!(
        services
            .asking
            .read_with(cx, |asking, _| asking.waiting().is_none())
    );
}

#[gpui::test]
fn after_three_that_left_a_program_waits_until_the_person_opens_its_sheet(cx: &mut TestAppContext) {
    let world = all_environments();
    let services = without_window(&world, cx);
    for copy in ["one", "two", "three"] {
        let program = world.program(signed(copy));
        wait_for_windows(1, cx);
        drop(program);
        wait_for_windows(0, cx);
    }
    let _program = world.program(signed("four"));
    let asking = services.asking;
    wait_without_window(cx, |cx| {
        asking.read_with(cx, |asking, _| asking.waiting().is_some())
    });
    assert!(cx.windows().is_empty());
    assert_eq!(cx.shown_system_notifications().len(), 3);
    asking.update(cx, Asking::show_again);
    wait_for_windows(1, cx);
}

#[gpui::test]
fn closing_the_small_window_is_no_answer(cx: &mut TestAppContext) {
    let world = all_environments();
    let services = without_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_windows(1, cx);
    let window = cx.windows()[0];
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    wait_for_windows(0, cx);
    assert!(
        services
            .asking
            .read_with(cx, |asking, _| asking.waiting().is_some())
    );
    assert!(world.access().agents.is_empty());

    let tag = cx.shown_system_notifications()[0].tag.clone();
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    wait_for_windows(1, cx);
    let main = VisualTestContext::from_window(cx.windows()[0], cx).into_mut();
    wait_for_sheet(main);
}

#[gpui::test]
fn the_main_window_takes_the_question_over(cx: &mut TestAppContext) {
    let world = all_environments();
    without_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_windows(1, cx);
    let small = cx.windows()[0];
    cx.update(main_window::open);
    wait_for_windows(1, cx);
    let main = cx.windows()[0];
    assert_ne!(main.window_id(), small.window_id());
    let main = VisualTestContext::from_window(main, cx).into_mut();
    wait_for_sheet(main);
}

#[gpui::test]
fn ticks_go_along_to_the_other_window(cx: &mut TestAppContext) {
    let world = all_environments();
    let services = without_window(&world, cx);
    let program = world.program(signed("helper"));
    wait_for_windows(1, cx);
    let small = VisualTestContext::from_window(cx.windows()[0], cx).into_mut();
    look_at_it(small);
    small.simulate_keystrokes("tab down space");

    cx.update(main_window::open);
    wait_for_windows(1, cx);
    let main = cx.windows()[0];
    let shown = VisualTestContext::from_window(main, cx).into_mut();
    wait_for_sheet(shown);
    cx.update_window(main, |_, window, _| window.remove_window())
        .unwrap();
    // Without the person asking for it.
    wait_for_windows(1, cx);
    assert_ne!(cx.windows()[0].window_id(), main.window_id());
    assert!(
        services
            .asking
            .read_with(cx, |asking, _| asking.to_show().is_some())
    );
    allow(VisualTestContext::from_window(cx.windows()[0], cx).into_mut());
    let both = [world.connections[0].id, world.connections[1].id];
    let seen = BTreeSet::from_iter(seen_by(program, &world));
    assert_eq!(seen, BTreeSet::from(both));
}

#[gpui::test]
fn the_arrow_keys_say_which_connection_they_are_on(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let _program = world.program(signed("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    cx.simulate_accessibility_activation();
    // The dialog around them has the keyboard.
    assert_eq!(pointed_at(cx), None);
    cx.simulate_keystrokes("tab");
    let environments = ["dev", "staging", "prod"];
    for environment in environments {
        let connection = pointed_at(cx).unwrap();
        assert!(connection.ends_with(environment), "{connection}");
        cx.simulate_keystrokes("down");
    }
}

#[gpui::test]
fn the_question_is_read_apart_from_the_name_of_the_program(cx: &mut TestAppContext) {
    let world = all_environments();
    let (_, cx) = open_window(&world, cx);
    let _program = world.program(unverified("helper"));
    wait_for_sheet(cx);
    look_at_it(cx);
    cx.simulate_accessibility_activation();
    let read = said(cx);
    let question = "Let this agent use your databases?";
    let names = read.iter().filter(|words| words.contains("“helper”"));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            "Its name, which any program can use: “helper”",
            "Name: “helper”"
        ]
    );
    // Of the dialog, and of its heading.
    assert_eq!(read.iter().filter(|words| *words == question).count(), 2);
}
