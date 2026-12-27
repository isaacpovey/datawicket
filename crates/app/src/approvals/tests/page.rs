use datawicket_core::{
    connection::{AgentId, Connection, RequestId},
    operation::Risk,
};
use datawicket_runtime::{AgentFailure, Outcome, Verdict};
use datawicket_store::{Approval, ApprovalDecision, History};
use gpui::{Modifiers, MouseButton, Pixels, Point};
use time::{Duration as Minutes, OffsetDateTime};

use super::*;
use crate::{
    approvals::page::{Decisions, RowKey},
    test_world::{press_at_once, screen_reader::said},
};

const MIB: usize = 1024 * 1024;
const WINDOW: (f32, f32) = (1_100., 700.);
const NOTE: (f32, f32) = (550., 672.);
const REJECT: (f32, f32) = (360., 672.);

fn at((x, y): (f32, f32)) -> Point<Pixels> {
    point(px(x), px(y))
}

pub(super) fn open_page<'a>(
    world: &World,
    cx: &'a mut TestAppContext,
) -> (Entity<ApprovalsPage>, Services, &'a mut VisualTestContext) {
    prepare(cx);
    let services = world.services(cx);
    let shown = services.clone();
    let (root, cx) = cx.add_window_view(|window: &mut Window, cx| {
        let page = cx.new(|cx| ApprovalsPage::new(shown, (window, cx)));
        page.focus_handle(cx).focus(window, cx);
        Root::new(page, window, cx)
    });
    let page = root.read_with(cx, |root, _| root.view().clone().downcast());
    cx.simulate_resize(size(px(WINDOW.0), px(WINDOW.1)));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (page.unwrap(), services, cx)
}

fn listed(page: &Entity<ApprovalsPage>, cx: &VisualTestContext) -> Vec<QuestionId> {
    page.read_with(cx, |page, _| page.questions.clone())
}

/// Selects the first question, as the person does.
pub(super) fn first_question(
    page: &Entity<ApprovalsPage>,
    (services, cx): (&Services, &mut VisualTestContext),
) -> Entity<Request> {
    wait_until(cx, |cx| {
        !waiting(services, cx).is_empty() && is_everything_counted(services, cx)
    });
    cx.simulate_keystrokes("down");
    let request = shown(page, cx).unwrap();
    wait_until(cx, |cx| has_seen_the_end(&request, cx));
    request
}

#[gpui::test]
fn what_was_approved_runs_and_its_result_shows_in_place(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let run = world.helper_runs("update orders; select orders");
    let request = first_question(&page, (&services, cx));
    let id = request.read_with(cx, |request, _| request.id());
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    let Outcome::Done(result) = world.block_on(run).unwrap().unwrap() else {
        panic!("it did not run");
    };
    assert_eq!(result.sets[0].rows.len(), 3);
    wait_until(cx, |cx| is_ended(&request, cx));
    assert_eq!(world.database.sources(), ["update orders", "select orders"]);
    assert_eq!(shown(&page, cx), Some(request));
    assert_eq!(listed(&page, cx), [id]);
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| page.decided().len() == 1)
    });
}

#[gpui::test]
fn keys_that_come_too_early_do_nothing_and_start_the_wait_again(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    cx.simulate_keystrokes("cmd-enter");
    for key in ["x", "cmd-enter", "cmd-backspace", "cmd-enter"] {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.simulate_keystrokes(key);
    }
    let is_waiting = request.read_with(cx, |request, _| matches!(request.stage, Stage::Waiting));
    assert!(is_waiting);
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    wait_until(cx, |cx| is_ended(&request, cx));
}

#[gpui::test]
fn rejecting_tells_the_agent_what_the_note_says(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let run = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    look_at_it(cx);
    cx.simulate_click(at(NOTE), Modifiers::none());
    cx.simulate_input("not today");
    look_at_it(cx);
    // For the text, not for the question.
    cx.simulate_keystrokes("cmd-enter up down cmd-enter");
    look_at_it(cx);
    assert_eq!(shown(&page, cx), Some(request));
    assert_eq!(waiting(&services, cx).len(), 1);
    cx.simulate_click(at(REJECT), Modifiers::none());
    let outcome = world.block_on(run).unwrap().unwrap();
    let Outcome::Rejected { note, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(note.as_deref(), Some("not today"));
    assert!(world.database.sources().is_empty());
}

#[gpui::test]
fn a_long_source_has_to_be_read_to_the_end(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs(&"update orders;\n".repeat(300));
    wait_for_questions(1, (&services, cx));
    cx.simulate_keystrokes("down");
    let request = shown(&page, cx).unwrap();
    for _ in 0..3 {
        look_at_it(cx);
        cx.simulate_keystrokes("cmd-enter");
    }
    assert!(!has_seen_the_end(&request, cx));
    assert_eq!(waiting(&services, cx).len(), 1);
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        has_seen_the_end(&request, cx)
    });
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    wait_for_questions(0, (&services, cx));
}

#[gpui::test]
fn an_answer_does_not_reach_the_next_question(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _first = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    let _second = world.helper_runs("update carts");
    wait_for_questions(2, (&services, cx));
    let second = waiting(&services, cx)[1];
    look_at_it(cx);
    press_at_once(cx, "cmd-enter cmd-enter cmd-enter");
    wait_until(cx, |cx| is_ended(&request, cx));
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(shown(&page, cx), Some(request));
    assert_eq!(waiting(&services, cx), [second]);

    // The key was on its way when the question appeared.
    cx.simulate_keystrokes("down cmd-enter");
    let request = shown(&page, cx).unwrap();
    assert_eq!(request.read_with(cx, |request, _| request.id()), second);
    look_at_it(cx);
    assert_eq!(waiting(&services, cx), [second]);
    assert_eq!(listed(&page, cx), [second]);
    assert_eq!(world.database.sources(), ["update orders"]);
}

#[gpui::test]
fn a_question_that_comes_while_nothing_is_shown_only_gets_a_row(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs("update orders");
    wait_for_questions(1, (&services, cx));
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(shown(&page, cx), None);
    assert_eq!(listed(&page, cx), waiting(&services, cx));
}

#[gpui::test]
fn one_of_two_expires_while_it_is_shown(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let first = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    let expired = request.read_with(cx, |request, _| request.id());
    world.clock.move_on(Minutes::minutes(6));
    let second = world.helper_runs("update carts");
    wait_for_questions(2, (&services, cx));
    look_at_it(cx);
    world.clock.move_on(Minutes::minutes(6));
    // Makes the broker look at its clock now.
    world.save_agent("other", &[]);
    let outcome = world.block_on(first).unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Expired { .. }), "{outcome:?}");
    wait_until(cx, |cx| is_ended(&request, cx));
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(shown(&page, cx), Some(request));

    cx.simulate_keystrokes("down");
    let request = shown(&page, cx).unwrap();
    page.update_in(cx, |page, window, cx| {
        page.select(RowKey::Question(expired), (window, cx));
    });
    assert_eq!(shown(&page, cx), Some(request.clone()));
    wait_until(cx, |cx| has_seen_the_end(&request, cx));
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-enter");
    let outcome = world.block_on(second).unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    assert_eq!(world.database.sources(), ["update carts"]);
}

#[gpui::test]
fn nothing_runs_on_a_connection_that_became_production(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let run = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    look_at_it(cx);
    world.save(Connection {
        environment: Environment::Production,
        ..world.connections[0].clone()
    });
    press_at_once(cx, "cmd-enter");
    let outcome = world.block_on(run).unwrap().unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Failed {
                error: AgentFailure::ConnectionChanged,
                ..
            }
        ),
        "{outcome:?}"
    );
    wait_until(cx, |cx| is_ended(&request, cx));
    assert!(world.database.sources().is_empty());
}

#[gpui::test]
fn old_decisions_do_not_pass_for_current_ones(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs("update orders");
    first_question(&page, (&services, cx));
    look_at_it(cx);
    cx.simulate_keystrokes("cmd-backspace");
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| page.decided().len() == 1)
    });
    world.change_outside("alter table approvals rename to elsewhere");
    let _run = world.helper_runs("update carts");
    wait_for_questions(1, (&services, cx));
    cx.simulate_keystrokes("down");
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| matches!(page.decisions, Decisions::Failed(_)))
    });
}

#[gpui::test]
fn what_was_pressed_before_a_change_is_no_answer(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    world.database.holds_previews.send_replace(true);
    let _run = world.helper_runs("update orders");
    wait_until(cx, |cx| !waiting(&services, cx).is_empty());
    cx.simulate_keystrokes("down");
    let request = shown(&page, cx).unwrap();
    wait_until(cx, |cx| has_seen_the_end(&request, cx));
    look_at_it(cx);
    cx.simulate_mouse_down(at(REJECT), MouseButton::Left, Modifiers::none());
    world.database.holds_previews.send_replace(false);
    wait_until(cx, |cx| is_everything_counted(&services, cx));
    cx.simulate_mouse_up(at(REJECT), MouseButton::Left, Modifiers::none());
    press_at_once(cx, "cmd-enter");
    look_at_it(cx);
    assert_eq!(waiting(&services, cx).len(), 1);
    cx.simulate_click(at(REJECT), Modifiers::none());
    wait_until(cx, |cx| is_ended(&request, cx));
    assert!(world.database.sources().is_empty());
}

#[gpui::test]
fn a_key_that_arrives_with_the_page_is_no_answer(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _run = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    let bring_window: fn(&Entity<ApprovalsPage>, &mut VisualTestContext) = |_, cx| {
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
    };
    let bring_tab = |page: &Entity<ApprovalsPage>, cx: &mut VisualTestContext| {
        page.update_in(cx, |page, window, cx| page.come_to_front((window, cx)));
    };
    for bring in [bring_window, bring_tab] {
        look_at_it(cx);
        bring(&page, cx);
        press_at_once(cx, "cmd-enter");
        cx.run_until_parked();
        let is_waiting =
            request.read_with(cx, |request, _| matches!(request.stage, Stage::Waiting));
        assert!(is_waiting);
    }
    look_at_it(cx);
    press_at_once(cx, "cmd-enter");
    wait_until(cx, |cx| is_ended(&request, cx));
}

#[gpui::test]
fn another_day_begins_while_the_page_is_open(cx: &mut TestAppContext) {
    let world = staging();
    let (page, _, cx) = open_page(&world, cx);
    let is_listed = |page: &ApprovalsPage| matches!(page.decisions, Decisions::Listed(_));
    wait_until(cx, |cx| page.read_with(cx, |page, _| is_listed(page)));
    // Only shows once the page reads them again.
    world.change_outside("alter table approvals rename to elsewhere");
    look_at_it(cx);
    assert!(page.read_with(cx, |page, _| is_listed(page)));
    cx.executor().advance_clock(Duration::from_hours(25));
    wait_until(cx, |cx| page.read_with(cx, |page, _| !is_listed(page)));
}

#[gpui::test]
fn long_sources_are_not_kept_as_titles(cx: &mut TestAppContext) {
    let world = staging();
    let history = History::new(world.store.clone());
    let source = "\u{202e}".repeat(MIB / 3);
    for _ in 0..8 {
        let approval = Approval {
            id: RequestId::generate(),
            agent: AgentId::generate(),
            connection: world.connections[0].id,
            source: source.clone(),
            reason: String::new(),
            risk: Risk::Change,
            asked_at: OffsetDateTime::now_utc(),
            decided_at: OffsetDateTime::now_utc(),
            decision: ApprovalDecision::Approved,
        };
        world.block_on(history.record_approval(approval)).unwrap();
    }
    let (page, _, cx) = open_page(&world, cx);
    let titles = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| {
            let titles = page.decided().iter().map(|it| it.title.clone());
            titles.collect::<Vec<_>>()
        })
    };
    wait_until(cx, |cx| !titles(cx).is_empty());
    assert_eq!(titles(cx), vec!["<U+202E>".repeat(120) + "…"; 8]);
}

/// All that a screen reader gets of the lists.
fn rows_read(cx: &mut VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    let read = said(cx).into_iter();
    let rows = read.skip_while(|words| words != "Pending requests").skip(1);
    rows.take_while(|words| words != "What an agent asks for")
        .collect()
}

#[gpui::test]
fn a_row_says_what_it_shows_with_the_name_of_the_agent_last(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    let _first = world.helper_runs("update orders");
    let request = first_question(&page, (&services, cx));
    let _second = world.helper_runs("update carts");
    wait_for_questions(2, (&services, cx));
    cx.simulate_accessibility_activation();
    let words = |table| {
        format!(
            "shop, PostgreSQL, staging. This agent wants to update rows in {table}. \
             Its name, which any program can use: “helper”"
        )
    };
    let rows = rows_read(cx);
    let rows: Vec<_> = rows.iter().filter_map(|row| row.split_once(". ")).collect();
    assert_eq!(rows.len(), 2);
    for ((left, rest), table) in rows.into_iter().zip(["orders", "carts"]) {
        assert!(left.starts_with("Expires in "), "{left}");
        assert_eq!(rest, words(table));
    }

    look_at_it(cx);
    cx.simulate_keystrokes("cmd-backspace");
    wait_until(cx, |cx| {
        is_ended(&request, cx) && page.read_with(cx, |page, _| page.decided().len() == 1)
    });
    let rows = rows_read(cx);
    let [first, second, .., earlier] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!(*first, format!("Not waiting. {}", words("orders")));
    assert!(second.ends_with(&words("carts")), "{second}");
    assert!(earlier.starts_with("Rejected, "), "{earlier}");
    assert!(earlier.ends_with(": update orders"), "{earlier}");
}

/// One with a source of so many lines.
fn open_earlier(
    (world, services, page): (&World, &Services, &Entity<ApprovalsPage>),
    lines: usize,
    cx: &mut VisualTestContext,
) {
    let source = format!("update orders;{}update carts", "\n".repeat(lines));
    let _run = world.helper_runs(&source);
    wait_for_questions(1, (services, cx));
    let question = waiting(services, cx)[0];
    world.answer((question, Verdict::Reject { note: None }));
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| page.decided().len() == 1)
    });
    cx.simulate_keystrokes("down");
}

#[gpui::test]
fn the_keys_scroll_an_earlier_decision_with_a_source_shown_in_full(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    open_earlier((&world, &services, &page), 59, cx);
    let scrolled = |cx: &mut VisualTestContext| {
        page.read_with(cx, |page, cx| match &page.shown {
            Shown::Earlier(earlier) => -earlier.read(cx).page.offset().y,
            Shown::Request(_) | Shown::Nothing => px(0.),
        })
    };
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        scrolled(cx) > px(0.)
    });
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pageup");
        scrolled(cx) == px(0.)
    });
}

#[gpui::test]
fn the_keys_scroll_the_source_of_an_earlier_decision(cx: &mut TestAppContext) {
    let world = staging();
    let (page, services, cx) = open_page(&world, cx);
    open_earlier((&world, &services, &page), 200, cx);
    cx.simulate_accessibility_activation();
    let reads = |line: &str, cx: &mut VisualTestContext| {
        said(cx).iter().any(|words| words.starts_with(line))
    };
    wait_until(cx, |cx| reads("Line 1:", cx));
    assert!(!reads("Line 201:", cx));
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pagedown");
        reads("Line 201:", cx)
    });
    wait_until(cx, |cx| {
        cx.simulate_keystrokes("pageup");
        reads("Line 1:", cx)
    });
}
