use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    sync::atomic::Ordering,
};

use datawicket_link::BRIDGE_NAME;
use gpui::{Pixels, size};

use super::{
    sheet::{self, has_sheet, look_at_it, open_window, wait_for_windows, without_window},
    *,
};
use crate::{
    actions::Quit,
    agents::{
        guide,
        installing::Step,
        recipes::Program::{self, Claude, Codex, Cursor},
    },
    main_window,
    test_world::{press_and_release, wait_until},
};

const CURSOR_FILE: &str = ".cursor/mcp.json";
const CLAUDE_FILE: &str = ".claude.json";
/// Can hold a key, so no program gets it to put it back.
const OLD_ENTRY: &str =
    r#"{"mcpServers":{"datawicket":{"command":"old","env":{"KEY":"from before"}}}}"#;

impl World {
    /// One where the app has its bridge next to it.
    fn with_bridge() -> Self {
        let world = Self::new(&[]);
        world.write((BRIDGE_NAME, ""));
        world
    }

    pub(crate) fn write(&self, (name, text): (&str, &str)) {
        fs::write(self.folder.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.folder.path().join(name)).ok()
    }

    pub(crate) fn add_program(&self, (name, script): (&str, &str)) {
        self.write((name, &format!("#!/bin/sh\n{script}\n")));
        let path = self.folder.path().join(name);
        fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    }

    /// Its settings are gone once it was asked to change them.
    fn add_careless_claude(&self) {
        self.write((CLAUDE_FILE, OLD_ENTRY));
        self.add_program((
            "claude",
            r#"echo '{}' > "$HOME/.claude.json"; [ "$2" = remove ]"#,
        ));
    }
}

fn open_guide<'a>(
    world: &World,
    cx: &'a mut TestAppContext,
) -> (Services, &'a mut VisualTestContext) {
    let (services, cx) = open_window(world, cx);
    show(&services, cx);
    (services, cx)
}

fn show(services: &Services, cx: &mut VisualTestContext) {
    cx.update(|window, cx| guide::show(&services.guide, (window, cx)));
    cx.run_until_parked();
}

/// The dialog takes its place in the frame after the one that it changed its height in.
fn click(button: &'static str, cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    sheet::click(button, cx);
}

fn is_at(
    (services, program): (&Services, Program),
    is_it: impl Fn(&Step) -> bool,
    cx: &TestAppContext,
) -> bool {
    services.guide.read_with(cx, |guide, _| {
        let mut installers = guide.installers.iter().flatten();
        let installer = installers.find(|it| it.recipe.program == program);
        is_it(&installer.unwrap().step)
    })
}

fn asks_about(at: (&Services, Program), cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        is_at(at, |step| matches!(step, Step::Asks { .. }), cx)
    });
}

#[gpui::test]
fn nothing_is_written_before_the_person_agrees(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    click("Install Cursor", cx);
    asks_about((&services, Cursor), cx);
    // Meant for what was there before.
    click("Make this change", cx);
    look_at_it(cx);
    assert_eq!(world.read(CURSOR_FILE), None);

    click("Make this change", cx);
    wait_until(cx, |cx| {
        is_at(
            (&services, Cursor),
            |step| matches!(step, Step::Installed),
            cx,
        )
    });
    assert!(world.read(CURSOR_FILE).unwrap().contains(BRIDGE_NAME));

    click("Install Cursor", cx);
    wait_until(cx, |cx| {
        let is_it = |step: &Step| matches!(step, Step::AlreadyInstalled);
        is_at((&services, Cursor), is_it, cx)
    });
}

#[gpui::test]
fn the_keyboard_installs_and_escape_closes(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    // Two buttons for each program.
    cx.simulate_keystrokes("tab tab tab tab tab tab");
    press_and_release(cx, "enter");
    asks_about((&services, Cursor), cx);
    look_at_it(cx);
    cx.simulate_keystrokes("tab tab");
    press_and_release(cx, "enter");
    wait_until(cx, |cx| {
        is_at(
            (&services, Cursor),
            |step| matches!(step, Step::Installed),
            cx,
        )
    });
    assert!(has_sheet(cx));
    cx.simulate_keystrokes("escape");
    wait_until(cx, |cx| !has_sheet(cx));
}

#[gpui::test]
fn saying_no_changes_nothing(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    click("Install Cursor", cx);
    asks_about((&services, Cursor), cx);
    look_at_it(cx);
    click("Cancel", cx);
    look_at_it(cx);
    assert!(is_at(
        (&services, Cursor),
        |step| matches!(step, Step::Ready),
        cx
    ));
    assert_eq!(world.read(CURSOR_FILE), None);
}

#[gpui::test]
fn a_program_that_is_not_found_can_still_be_copied(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    for (button, program) in [("Install Claude Code", Claude), ("Install Codex", Codex)] {
        click(button, cx);
        wait_until(cx, |cx| {
            is_at(
                (&services, program),
                |step| matches!(step, Step::NotFound),
                cx,
            )
        });
    }
    // The first tab goes to the first of these.
    cx.simulate_keystrokes("escape");
    show(&services, cx);
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.starts_with("claude mcp add"));
}

#[gpui::test]
fn a_program_that_fails_leaves_the_settings_and_says_so(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("codex", "echo no >&2; exit 1"));
    let (services, cx) = open_guide(&world, cx);
    click("Install Codex", cx);
    asks_about((&services, Codex), cx);
    look_at_it(cx);
    click("Make this change", cx);
    wait_until(cx, |cx| {
        is_at(
            (&services, Codex),
            |step| matches!(step, Step::Failed(_)),
            cx,
        )
    });
    // Nothing is lost, so it can be closed.
    cx.simulate_keystrokes("escape");
    wait_until(cx, |cx| !has_sheet(cx));
}

fn has_lost(services: &Services, cx: &TestAppContext) -> bool {
    let has_lost = |step: &Step| matches!(step, Step::NotPutBack { .. });
    is_at((services, Claude), has_lost, cx)
}

#[gpui::test]
fn an_old_entry_stays_until_the_person_closes_it(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let (services, cx) = open_guide(&world, cx);
    click("Install Claude Code", cx);
    asks_about((&services, Claude), cx);
    look_at_it(cx);
    click("Make this change", cx);
    wait_until(cx, |cx| has_lost(&services, cx));

    look_at_it(cx);
    cx.simulate_keystrokes("escape");
    click("Install Claude Code", cx);
    look_at_it(cx);
    assert!(has_sheet(cx) && has_lost(&services, cx));

    click("Copy the old entry", cx);
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("from before"));
    click("I have it, close", cx);
    assert!(!has_lost(&services, cx));
}

fn quits(world: &World) -> usize {
    world.quits.load(Ordering::Relaxed)
}

/// Starts an install in a main window.
fn install<'a>(
    program: &'static str,
    (world, cx): (&World, &'a mut TestAppContext),
) -> (Services, &'a mut VisualTestContext) {
    let services = without_window(world, cx);
    cx.update(main_window::open);
    wait_for_windows(1, cx);
    let window = VisualTestContext::from_window(cx.windows()[0], cx).into_mut();
    show(&services, window);
    click(program, window);
    wait_until(window, |cx| cx.debug_bounds("Make this change").is_some());
    look_at_it(window);
    click("Make this change", window);
    (services, window)
}

#[gpui::test]
fn quitting_waits_for_an_install_and_then_goes_on(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    // Until the test lets it.
    world.add_program((
        "codex",
        r#"while [ ! -e "$HOME/go on" ]; do sleep 0.01; done"#,
    ));
    let (services, cx) = install("Install Codex", (&world, cx));
    cx.deactivate_window();
    cx.dispatch_action(Quit);
    assert_eq!(quits(&world), 0);
    assert!(has_sheet(cx));
    assert!(cx.update(|window, _| window.is_window_active()));
    world.write(("go on", ""));
    wait_until(cx, |cx| {
        !is_at(
            (&services, Codex),
            |step| matches!(step, Step::Installing),
            cx,
        )
    });
    assert_eq!(quits(&world), 1);
}

#[gpui::test]
fn quitting_waits_until_the_person_has_an_old_entry(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let (services, cx) = install("Install Claude Code", (&world, cx));
    wait_until(cx, |cx| has_lost(&services, cx));
    cx.dispatch_action(Quit);
    look_at_it(cx);
    assert_eq!(quits(&world), 0);
    assert!(has_sheet(cx) && has_lost(&services, cx));
    click("I have it, close", cx);
    assert_eq!(quits(&world), 1);
}

#[gpui::test]
fn an_old_entry_stays_when_the_bridge_is_gone(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let (services, cx) = install("Install Claude Code", (&world, cx));
    wait_until(cx, |cx| has_lost(&services, cx));
    fs::remove_file(world.folder.path().join(BRIDGE_NAME)).unwrap();
    show(&services, cx);
    assert!(has_lost(&services, cx));
}

#[gpui::test]
fn only_one_program_is_looked_at_at_a_time(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    services.guide.update(cx, |guide, cx| {
        guide.look(Cursor, cx);
        guide.look(Codex, cx);
    });
    let is_ready = |step: &Step| matches!(step, Step::Ready);
    assert!(is_at((&services, Codex), is_ready, cx));
    asks_about((&services, Cursor), cx);
}

/// How much of what there is to read is out of view, and how far the person got.
fn left_to_read(services: &Services, cx: &mut VisualTestContext) -> (Pixels, Pixels) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    services.guide.read_with(cx, |guide, _| {
        let mut installers = guide.installers.iter().flatten();
        let asking = installers.find(|it| it.step.is_question()).unwrap();
        (asking.read.max_offset().y, -asking.read.offset().y)
    })
}

#[gpui::test]
fn a_change_is_shown_whole_or_can_be_read_with_the_arrows(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let (services, cx) = open_guide(&world, cx);
    cx.simulate_resize(size(px(1440.), px(900.)));
    click("Install Claude Code", cx);
    asks_about((&services, Claude), cx);
    assert_eq!(left_to_read(&services, cx).0, px(0.));

    let smallest = size(px(880.), px(520.));
    cx.simulate_resize(smallest);
    let (hidden, _) = left_to_read(&services, cx);
    assert!(hidden > px(0.));
    let agree = cx.debug_bounds("Make this change").unwrap();
    assert!(agree.bottom() < smallest.height);
    for _ in 0..50 {
        cx.simulate_keystrokes("down");
    }
    assert_eq!(left_to_read(&services, cx), (hidden, hidden));
}

#[gpui::test]
fn an_old_entry_comes_back_when_its_window_was_closed(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let services = without_window(&world, cx);
    cx.update(main_window::open);
    wait_for_windows(1, cx);
    let first = cx.windows()[0];
    let window = VisualTestContext::from_window(first, cx).into_mut();
    show(&services, window);
    click("Install Claude Code", window);
    asks_about((&services, Claude), window);
    look_at_it(window);
    click("Make this change", window);
    cx.update_window(first, |_, window, _| window.remove_window())
        .unwrap();
    wait_for_windows(0, cx);

    wait_for_windows(1, cx);
    assert_ne!(cx.windows()[0].window_id(), first.window_id());
    assert!(has_lost(&services, cx));
    let window = VisualTestContext::from_window(cx.windows()[0], cx).into_mut();
    wait_until(window, has_sheet);
}
