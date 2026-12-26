use std::sync::Arc;

use datawicket_runtime::{Moment, Outcome, Verdict};
use gpui_component::WindowExt;
use time::Duration as Minutes;

use super::{
    page::{first_question, open_page},
    *,
};
use crate::{
    approvals::{ending::Words, parts::Part, request::Place},
    test_world::{connection, press_at_once, programs::signed, screen_reader::said},
};

/// The same request on the page and in the small window, at once.
fn in_both_windows(
    services: &Services,
    cx: &mut TestAppContext,
) -> [(Entity<Request>, VisualTestContext); 2] {
    [Place::Page, Place::SmallWindow].map(|place| {
        let window = cx.add_empty_window();
        wait_for_questions(1, (services, window));
        let services = services.clone();
        let request = window.update(|window, cx| {
            let question = services.waiting.read(cx).questions().next().unwrap();
            let shown = (Arc::clone(question), place, services.clone());
            let keyboard = cx.focus_handle();
            let request = cx.new(|cx| Request::new(shown, keyboard, (window, cx)));
            let root = request.clone();
            window.replace_root(cx, |window, cx| Root::new(root, window, cx));
            request
        });
        window.run_until_parked();
        (request, window.clone())
    })
}

#[track_caller]
fn assert_facts(world: &World, (source, facts): (&str, &[&'static str]), cx: &mut TestAppContext) {
    prepare(cx);
    let services = world.services(cx);
    let _run = world.helper_runs(source);
    for (_, mut window) in in_both_windows(&services, cx) {
        for fact in facts {
            assert!(window.debug_bounds(fact).is_some(), "{fact}");
        }
    }
}

#[gpui::test]
fn the_small_window_says_the_same_as_the_page(cx: &mut TestAppContext) {
    let mut shop = connection(Environment::Staging);
    shop.target.database = Some("shop".to_owned());
    shop.target.user = Some("app_agent".to_owned());
    let facts = [
        "Rows matched",
        "Take care",
        "Database",
        "Runs as",
        "Why it asked",
    ];
    assert_facts(&World::of(vec![shop]), ("call clear_orders", &facts), cx);
}

#[gpui::test]
fn a_script_that_names_no_changes_keeps_its_warnings(cx: &mut TestAppContext) {
    let world = staging();
    world.ask_about_reads();
    let facts = ["script", "danger of the script"];
    assert_facts(&world, ("script find orders", &facts), cx);
}

/// Reads ran after the first question, so no view may say that nothing did.
#[gpui::test]
fn both_windows_say_what_came_before_the_ending(cx: &mut TestAppContext) {
    for verdict in [Some(Verdict::Reject { note: None }), None] {
        let world = staging();
        world.ask_about_reads();
        prepare(cx);
        let services = world.services(cx);
        let _run = world.helper_runs("select orders; surprise update orders");
        let [(page, mut window), (small, _)] = in_both_windows(&services, cx);
        let window = &mut window;
        let first = waiting(&services, window)[0];
        world.answer((first, Verdict::RunOnce));
        wait_until(
            window,
            |cx| matches!(waiting(&services, cx)[..], [second] if second != first),
        );
        match verdict {
            Some(verdict) => world.answer((waiting(&services, window)[0], verdict)),
            None => {
                world.clock.move_on(Minutes::minutes(11));
                // Makes the broker look at its clock now.
                world.save_agent("other", &[]);
            }
        }
        let asked = Moment::WhileItRan { needed: 1 };
        let words = [
            Outcome::Rejected { note: None, asked },
            Outcome::Expired { asked },
        ]
        .map(|outcome| Words::of(Some(&outcome)));
        for request in [page, small] {
            wait_until(window, |cx| is_ended(&request, cx));
            request.read_with(window, |request, _| {
                let Stage::Ended(ending) = &request.stage else {
                    panic!("it goes on");
                };
                assert!(words.contains(&ending.words), "{:?}", ending.words);
            });
        }
    }
}

/// It can close by itself, right when the person clicks on it.
#[gpui::test]
fn a_click_that_was_meant_for_what_lay_above_is_no_answer(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    cx.update(|window, cx| window.open_dialog(cx, |dialog, _, _| dialog));
    look_at_it(cx);
    cx.update(|window, cx| window.close_dialog(cx));
    assert_no_answer(&request, cx);

    let _program = world.program(signed("stranger"));
    let sheet = |cx: &mut VisualTestContext| {
        services
            .asking
            .read_with(cx, |asking, _| asking.to_show().map(|it| it.id))
    };
    wait_until(cx, |cx| sheet(cx).is_some());
    look_at_it(cx);
    let shown = sheet(cx).unwrap();
    cx.update(|_, cx| {
        let asking = &services.asking;
        asking.update(cx, |asking, cx| asking.put_aside(shown, cx));
    });
    assert_no_answer(&request, cx);
    look_at_it(cx);
    press_at_once(cx, "cmd-enter");
    wait_until(cx, |cx| is_ended(&request, cx));
}

#[track_caller]
fn assert_no_answer(request: &Entity<Request>, cx: &mut VisualTestContext) {
    press_at_once(cx, "cmd-enter");
    cx.run_until_parked();
    let is_waiting = request.read_with(cx, |request, _| matches!(request.stage, Stage::Waiting));
    assert!(is_waiting);
}

#[gpui::test]
fn only_the_operations_in_view_are_drawn(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs(&"update orders;".repeat(300));
    wait_for_questions(1, (&services, cx));
    cx.simulate_keystrokes("down");
    assert!(shown(&page, cx).is_some());
    cx.run_until_parked();
    assert!(cx.debug_bounds("operation 299").is_none());
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        cx.debug_bounds("operation 299").is_some()
    });
    assert!(cx.debug_bounds("operation 0").is_none());
}

#[gpui::test]
fn the_keys_reach_everything_in_a_low_window(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs(&"update orders;\n".repeat(100));
    wait_for_questions(1, (&services, cx));
    cx.simulate_keystrokes("down");
    cx.simulate_resize(size(px(900.), px(360.)));
    let request = shown(&page, cx).unwrap();
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        has_seen_the_end(&request, cx)
    });
    // Or a step would pass over lines that nobody saw.
    let view = request.read_with(cx, |request, _| request.list.viewport_bounds());
    assert!(cx.debug_bounds("source").unwrap().size.height <= view.size.height);
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        cx.debug_bounds("operation 99").is_some()
    });
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pageup");
        cx.debug_bounds("heading").is_some()
    });
}

/// What a screen reader gets, from top to bottom, but for the time.
fn read_out((height, cx): (f32, &mut VisualTestContext)) -> Vec<String> {
    cx.simulate_resize(size(px(460.), px(height)));
    cx.run_until_parked();
    let read = said(cx).into_iter();
    read.filter(|words| !words.starts_with("Expires")).collect()
}

/// A part can start between where the list ends and where it says that it ends.
#[gpui::test]
fn a_low_window_reads_the_same_as_a_high_one(cx: &mut TestAppContext) {
    let world = staging();
    prepare(cx);
    let services = world.services(cx);
    let _run = world.helper_runs("call clear_orders");
    let [_, (_, mut window)] = in_both_windows(&services, cx);
    window.simulate_accessibility_activation();
    look_at_it(&mut window);
    let all = read_out((900., &mut window));
    let place = |words: &str| all.iter().position(|it| it.starts_with(words)).unwrap();
    assert!(place("Line 1") < place("Take care"));
    assert!(place("Take care") < place("Open in"));
    assert!(place("Open in") < place("Reject"));
    for height in (200_u16..520).step_by(4) {
        assert_eq!(read_out((height.into(), &mut window)), all, "{height}");
    }
}

/// Without a height, the list draws nothing of the part that it is scrolled to.
#[gpui::test]
fn a_window_without_room_reads_the_same_as_a_high_one(cx: &mut TestAppContext) {
    let world = staging();
    prepare(cx);
    let services = world.services(cx);
    let _run = world.helper_runs("call clear_orders");
    let [_, (request, mut window)] = in_both_windows(&services, cx);
    window.simulate_accessibility_activation();
    look_at_it(&mut window);
    let all = read_out((900., &mut window));
    read_out((300., &mut window));
    request.update(&mut window, |request, cx| {
        request.list.scroll_by(px(5.));
        cx.notify();
    });
    let low = read_out((40., &mut window));
    let view = request.read_with(&window, |request, _| request.list.viewport_bounds());
    assert_eq!(view.size.height, px(0.));
    assert_eq!(low, all);
}

/// Makes the source so long that what came of it is not in view together with the end.
const EMPTY_LINES: &str = "\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n";

/// What a screen reader gets of a run that ended, at the top and then scrolled past the ending.
fn read_ended((source, cx): (&str, &mut TestAppContext)) -> [Vec<String>; 2] {
    let world = staging();
    prepare(cx);
    let services = world.services(cx);
    let _run = world.helper_runs(&format!("{source}{EMPTY_LINES}"));
    let [(request, mut window), _] = in_both_windows(&services, cx);
    world.answer((waiting(&services, &window)[0], Verdict::RunOnce));
    let cx = &mut window;
    wait_until(cx, |cx| is_ended(&request, cx));
    cx.simulate_accessibility_activation();
    look_at_it(cx);
    let top = read_out((400., cx));
    let has_ending = |request: &Request| {
        let ending = request.parts.iter().position(|part| *part == Part::Ending);
        request.parts_in_view().contains(&ending.unwrap())
    };
    assert!(request.read_with(cx, |request, _| has_ending(request)));
    request.update(cx, |request, cx| {
        request.list.scroll_by(px(5_000.));
        cx.notify();
    });
    let scrolled = read_out((400., cx));
    assert!(!request.read_with(cx, |request, _| has_ending(request)));
    [top, scrolled]
}

#[gpui::test]
fn an_ending_reads_the_same_out_of_view(cx: &mut TestAppContext) {
    for (source, expected) in [
        ("update orders; fail orders", ["5 changed: update orders"]),
        ("update orders; print hello", ["It printed: hello"]),
        ("update orders; say hello", ["It printed: say hello"]),
        (
            "update orders; print hello 101",
            ["Not shown here: 1 more line"],
        ),
    ] {
        let [top, scrolled] = read_ended((source, cx));
        assert_eq!(top, scrolled);
        for line in expected {
            assert_eq!(top.iter().filter(|it| *it == line).count(), 1, "{line}");
        }
    }
}

#[gpui::test]
fn results_out_of_view_are_counted(cx: &mut TestAppContext) {
    let source = "update orders; select orders; leave found; print hello";
    let [top, scrolled] = read_ended((source, cx));
    let not_at_the_top: Vec<_> = scrolled.iter().filter(|it| !top.contains(it)).collect();
    assert_eq!(not_at_the_top.len(), 1, "{not_at_the_top:?}");
    assert!(not_at_the_top[0].starts_with("2 results"));
    assert!(top.contains(&"3 rows".to_owned()));
    assert!(top.contains(&"A value: found".to_owned()));
    assert!(scrolled.contains(&"It printed: hello".to_owned()));
}
