use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    sync::atomic::Ordering,
};

use datawicket_link::BRIDGE_NAME;
use datawicket_mcp::ClaudeProfile;
use gpui::{Pixels, size};

use super::{
    sheet::{self, has_sheet, look_at_it, open_window, wait_for_windows, without_window},
    *,
};
use crate::{
    actions::Quit,
    agents::{
        guide,
        guide::Agents,
        installing::Step,
        recipes::Program::{self, Codex, Cursor},
    },
    main_window,
    test_world::{press_and_release, wait_until},
};

const CLAUDE: Program = Program::Claude(ClaudeProfile::Usual);
const CURSOR_FILE: &str = ".cursor/mcp.json";
const CLAUDE_FILE: &str = ".claude.json";
/// Can hold a key, so no program gets it to put it back.
const OLD_ENTRY: &str =
    r#"{"mcpServers":{"datawicket":{"command":"old","env":{"KEY":"from before"}}}}"#;

/// What each of them does to add an entry.
const CLAUDE_WRITES: &str = r#"echo "$@" >> "$HOME/calls"; printf '{"mcpServers":{"datawicket":{"type":"stdio","command":"%s","args":[],"env":{}}}}' "$7" > "${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json""#;
const CODEX_WRITES: &str = r#"echo "$@" >> "$HOME/calls"; mkdir -p "$HOME/.codex"; printf '[mcp_servers.datawicket]\ncommand = "%s"\n' "$5" > "$HOME/.codex/config.toml""#;

impl World {
    /// One where the app has its bridge next to it.
    fn with_bridge() -> Self {
        let world = Self::new(&[]);
        world.write((BRIDGE_NAME, ""));
        fs::create_dir(world.folder.path().join(".cursor")).unwrap();
        fs::create_dir(world.folder.path().join(".t3")).unwrap();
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

    /// Adds what it is told to, once it has done this.
    pub(crate) fn add_codex(&self, first: &str) {
        self.add_program(("codex", &format!("{first}\n{CODEX_WRITES}")));
    }

    /// Another folder of Claude Code, with these settings.
    fn add_profile(&self, (name, settings): (&str, &str)) -> Program {
        let folder = self.folder.path().join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(CLAUDE_FILE), settings).unwrap();
        Program::Claude(ClaudeProfile::Folder(folder))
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
    wait_until(cx, |cx| {
        services
            .guide
            .read_with(cx, |guide, _| !matches!(guide.agents, Agents::Looking))
    });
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
        let mut installers = guide.installers().iter();
        is_it(&installers.find(|it| it.program == program).unwrap().step)
    })
}

fn asks_about((services, program): (&Services, Program), cx: &mut VisualTestContext) {
    wait_until(cx, |cx| asked_about(services, cx).contains(&program));
}

fn asked_about(services: &Services, cx: &TestAppContext) -> Vec<Program> {
    services.guide.read_with(cx, |guide, _| {
        let changes = guide.question.iter().flat_map(|it| &it.changes);
        changes.map(|(program, _)| program.clone()).collect()
    })
}

#[gpui::test]
fn nothing_is_written_before_the_person_agrees(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    click("Add Cursor", cx);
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

    // The next time it is known.
    show(&services, cx);
    let is_connected = |step: &Step| matches!(step, Step::Connected);
    assert!(is_at((&services, Cursor), is_connected, cx));
}

#[gpui::test]
fn the_keyboard_installs_and_escape_closes(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    // One button for each program that is not found, and two for Cursor.
    cx.simulate_keystrokes("tab tab tab tab");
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
    click("Add Cursor", cx);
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
    for program in [CLAUDE, Codex] {
        let is_missing = |step: &Step| matches!(step, Step::NotFound);
        assert!(is_at((&services, program), is_missing, cx));
    }
    // The first tab goes to the first of these.
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.starts_with("claude mcp add"));
}

#[gpui::test]
fn one_question_adds_every_agent(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("claude", CLAUDE_WRITES));
    world.add_codex("");
    let work = world.add_profile((".claude-work", "{}"));
    let all = [CLAUDE, work, Codex, Cursor];

    let (services, cx) = open_guide(&world, cx);
    for answer in ["Cancel", "Make this change"] {
        click("Add all", cx);
        asks_about((&services, Cursor), cx);
        assert_eq!(asked_about(&services, cx), all);
        let shown = services.guide.read_with(cx, |guide, _| {
            guide.question.as_ref().unwrap().text.to_string()
        });
        for file in [
            CLAUDE_FILE,
            ".claude-work/.claude.json",
            ".codex/config.toml",
            CURSOR_FILE,
        ] {
            let file = world.folder.path().join(file);
            assert!(shown.contains(file.to_str().unwrap()), "{shown}");
        }
        look_at_it(cx);
        assert_eq!((world.read("calls"), world.read(CURSOR_FILE)), (None, None));
        click(answer, cx);
    }
    for program in all {
        wait_until(cx, |cx| {
            let is_done = |step: &Step| matches!(step, Step::Installed);
            is_at((&services, program.clone()), is_done, cx)
        });
    }
    assert_eq!(world.read("calls").unwrap().lines().count(), 3);
    show(&services, cx);
    assert!(cx.debug_bounds("Add all").is_none());
}

#[gpui::test]
fn an_old_entry_that_is_lost_later_waits_its_turn(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let work = world.add_profile((".claude-work", &OLD_ENTRY.replace("before", "work")));
    world.write((CLAUDE_FILE, OLD_ENTRY));
    world.add_program((
        "claude",
        r#"echo '{}' > "${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json"; [ "$2" = remove ]"#,
    ));
    let (services, cx) = open_guide(&world, cx);
    click("Add all", cx);
    asks_about((&services, work.clone()), cx);
    look_at_it(cx);
    click("Make this change", cx);
    let is_lost = |step: &Step| matches!(step, Step::NotPutBack { .. });
    wait_until(cx, |cx| is_at((&services, work.clone()), is_lost, cx));

    look_at_it(cx);
    click("I have it, close", cx);
    // The second of a double click.
    click("I have it, close", cx);
    assert!(is_at((&services, work.clone()), is_lost, cx));
    look_at_it(cx);
    click("Copy the old entry", cx);
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("from work"));
}

#[gpui::test]
fn a_closed_window_stays_closed_while_nothing_is_lost(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("claude", CLAUDE_WRITES));
    world.add_codex(r#"while [ ! -e "$HOME/go on" ]; do sleep 0.01; done"#);
    let (services, _) = install("Add all", (&world, cx));
    let first = cx.windows()[0];
    cx.update_window(first, |_, window, _| window.remove_window())
        .unwrap();
    let is_done = |step: &Step| matches!(step, Step::Installed);
    let windows_after = |cx: &mut TestAppContext, program: Program| {
        for _ in 0..400 {
            cx.run_until_parked();
            if is_at((&services, program.clone()), is_done, cx) {
                return cx.windows().len();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("it was not added");
    };
    assert_eq!(windows_after(cx, CLAUDE), 0);
    world.write(("go on", ""));
    assert_eq!(windows_after(cx, Codex), 0);
}

#[gpui::test]
fn settings_that_cannot_be_read_are_not_guessed_at(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("claude", ""));
    world.add_program(("codex", ""));
    world.write((CLAUDE_FILE, "{"));
    fs::create_dir(world.folder.path().join(".t3/userdata")).unwrap();
    world.write((".t3/userdata/settings.json", "{"));
    let (services, cx) = open_guide(&world, cx);
    let is_unclear = |step: &Step| matches!(step, Step::Unclear(_));
    assert!(is_at((&services, CLAUDE), is_unclear, cx));
    assert!(cx.debug_bounds("Open T3 Code").is_none());
    click("Add all", cx);
    asks_about((&services, Cursor), cx);
    assert_eq!(asked_about(&services, cx), [Codex, Cursor]);
}

#[gpui::test]
fn a_program_that_is_gone_is_not_added(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let bridge = world.folder.path().join(BRIDGE_NAME);
    let entry = serde_json::json!({ "mcpServers": { "datawicket": { "command": bridge } } });
    world.write((CLAUDE_FILE, &entry.to_string()));
    let (services, cx) = open_guide(&world, cx);
    let is_missing = |step: &Step| matches!(step, Step::NotFound);
    assert!(is_at((&services, CLAUDE), is_missing, cx));
}

#[gpui::test]
fn t3_code_that_is_connected_has_nothing_to_press(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let bridge = world.folder.path().join(BRIDGE_NAME);
    fs::create_dir(world.folder.path().join(".t3/userdata")).unwrap();
    let transport =
        serde_json::json!({ "type": "stdio", "command": bridge, "args": [], "env": [] });
    let server = serde_json::json!({ "enabled": true, "transport": transport });
    let settings = serde_json::json!({ "mcpServers": { "datawicket": server } });
    world.write((".t3/userdata/settings.json", &settings.to_string()));
    let (_services, cx) = open_guide(&world, cx);
    assert!(cx.debug_bounds("Add Cursor").is_some());
    assert!(cx.debug_bounds("Open T3 Code").is_none());
}

#[gpui::test]
fn t3_code_opens_with_the_request_that_is_shown(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    let (services, cx) = open_guide(&world, cx);
    let shown = services
        .guide
        .read_with(cx, |guide, _| guide.t3_code.clone());
    click("Open T3 Code", cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        shown.map(|it| it.link).as_deref()
    );

    click("Add Cursor", cx);
    asks_about((&services, Cursor), cx);
    look_at_it(cx);
    assert!(cx.debug_bounds("Open T3 Code").is_none());
}

#[gpui::test]
fn the_smallest_window_shows_every_agent_with_the_arrows(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("claude", ""));
    for number in 0..10 {
        world.add_profile((&format!(".claude-{number}"), "{}"));
    }
    let (_services, cx) = open_guide(&world, cx);
    let smallest = size(px(880.), px(520.));
    cx.simulate_resize(smallest);
    let last = cx.debug_bounds("Open T3 Code").unwrap();
    assert!(last.top() > smallest.height);
    for _ in 0..20 {
        cx.simulate_keystrokes("down");
    }
    let last = cx.debug_bounds("Open T3 Code").unwrap();
    assert!(last.bottom() < smallest.height);
    click("Open T3 Code", cx);
    assert!(cx.opened_url().is_some());
}

#[gpui::test]
fn a_program_that_fails_leaves_the_settings_and_says_so(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("codex", "echo no >&2; exit 1"));
    let (services, cx) = open_guide(&world, cx);
    click("Add Codex", cx);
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
    is_at((services, CLAUDE), has_lost, cx)
}

#[gpui::test]
fn an_old_entry_stays_until_the_person_closes_it(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let (services, cx) = open_guide(&world, cx);
    click("Add Claude Code", cx);
    asks_about((&services, CLAUDE), cx);
    look_at_it(cx);
    click("Make this change", cx);
    wait_until(cx, |cx| has_lost(&services, cx));

    look_at_it(cx);
    cx.simulate_keystrokes("escape");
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
    world.add_codex(r#"while [ ! -e "$HOME/go on" ]; do sleep 0.01; done"#);
    let (services, cx) = install("Add Codex", (&world, cx));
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
    let (services, cx) = install("Add Claude Code", (&world, cx));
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
    let (services, cx) = install("Add Claude Code", (&world, cx));
    wait_until(cx, |cx| has_lost(&services, cx));
    fs::remove_file(world.folder.path().join(BRIDGE_NAME)).unwrap();
    show(&services, cx);
    assert!(has_lost(&services, cx));
}

#[gpui::test]
fn only_one_program_is_looked_at_at_a_time(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_program(("codex", ""));
    let (services, cx) = open_guide(&world, cx);
    cx.update(|window, cx| {
        services.guide.update(cx, |guide, cx| {
            guide.look(vec![Cursor], (window, cx));
            guide.look(vec![Codex], (window, cx));
        });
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
        assert!(guide.question.is_some());
        (guide.read.max_offset().y, -guide.read.offset().y)
    })
}

#[gpui::test]
fn a_change_is_shown_whole_or_can_be_read_with_the_arrows(cx: &mut TestAppContext) {
    let world = World::with_bridge();
    world.add_careless_claude();
    let long = OLD_ENTRY.replace("before", &"before ".repeat(100));
    world.write((CLAUDE_FILE, &long));
    let (services, cx) = open_guide(&world, cx);
    cx.simulate_resize(size(px(1440.), px(900.)));
    click("Add Claude Code", cx);
    asks_about((&services, CLAUDE), cx);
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
    click("Add Claude Code", window);
    asks_about((&services, CLAUDE), window);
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
