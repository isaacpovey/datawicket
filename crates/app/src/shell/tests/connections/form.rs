//! From a URL to a deleted connection without touching the mouse.

use std::{env, fs, path::Path, process::Command};

use datawicket_core::connection::{Connection, EngineId};
use gpui::ClipboardItem;

use super::*;

const URL: &str = "postgres://app:hunter2@localhost/shop";
const PASSWORD: &str = "hunter2";

/// How often Tab goes from the URL to the button that tests, past each choice.
const TO_TEST: usize = 19;

impl Opened<'_> {
    fn paste(&mut self, text: &str) {
        let text = ClipboardItem::new_string(text.to_owned());
        self.cx.write_to_clipboard(text);
        self.cx.simulate_keystrokes("cmd-v");
    }

    fn form_from(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        assert_eq!(self.open_tabs(), 1);
    }

    /// Of the selected connection, next to one open tab.
    fn change_host(&mut self) {
        self.cx.simulate_keystrokes("cmd-e shift-tab");
        self.paste("postgres://db.example.com/shop");
        assert_eq!(self.open_tabs(), 2);
        self.cx.simulate_keystrokes("cmd-enter");
        self.wait_for(Self::open_tabs, &1);
    }

    fn open_tabs(&mut self) -> usize {
        self.shell
            .read_with(self.cx, |shell, _| shell.tabs.iter().count())
    }

    fn used_passwords(&mut self) -> usize {
        let used = self.database.passwords.lock().unwrap();
        assert!(used.iter().all(|it| it == PASSWORD));
        used.len()
    }

    fn password_of(&mut self, name: &str) -> bool {
        let Item::Connection(id) = self.item(name) else {
            panic!("not a connection");
        };
        self.runtime
            .block_on(self.saved.secrets.get(id))
            .unwrap()
            .is_some()
    }
}

#[gpui::test]
fn the_keyboard_alone_makes_tests_saves_moves_and_deletes_a_connection(cx: &mut TestAppContext) {
    let mut it = open_on(World::with_urls(vec![]), "old/", cx);
    it.form_from("cmd-n");
    it.paste(URL);
    it.cx.simulate_keystrokes(&["tab"; TO_TEST].join(" "));
    press_and_release(it.cx, "enter");
    it.wait_for(Opened::used_passwords, &1);
    assert_eq!(it.outline(), "old/");

    it.cx.simulate_keystrokes("cmd-enter");
    it.wait_for_outline("old/\nshop");
    it.wait_for_rows(&["v old 0", "shop*", "(Empty)"]);
    assert_eq!((it.open_tabs(), it.used_passwords()), (0, 2));

    it.move_to_first_folder();
    it.wait_for_outline("old/\n  shop");

    it.form_from("cmd-e");
    it.cx.simulate_keystrokes("cmd-a");
    it.cx.simulate_input("orders");
    it.cx.simulate_keystrokes("cmd-enter");
    it.wait_for_outline("old/\n  orders");
    it.wait_for(Opened::open_tabs, &0);
    assert!(it.password_of("orders"));

    it.form_from("cmd-e");
    it.cx.simulate_keystrokes("tab");
    press_and_release(it.cx, "enter");
    it.cx.simulate_keystrokes("down enter cmd-enter");
    it.wait_for_outline("old/\norders");
    it.wait_for(Opened::open_tabs, &0);

    it.cx.simulate_keystrokes("cmd-backspace");
    it.answer(&["tab", "enter"]);
    it.wait_for_outline("old/");
}

/// With a run that was started on its only connection, which is selected.
fn open_with_run<'a>((text, is_slow): (&str, bool), cx: &'a mut TestAppContext) -> Opened<'a> {
    let shop = Connection {
        engine: EngineId("postgres".to_owned()),
        ..connection(Environment::Development)
    };
    let it = open_on(World::with_urls(vec![shop]), "", cx);
    it.database.is_slow.send_replace(is_slow);
    it.cx.simulate_keystrokes("cmd-t");
    enable_console_writes(it.cx);
    it.cx.simulate_input(text);
    it.cx.simulate_keystrokes("shift-cmd-enter cmd-0 down");
    it
}

#[gpui::test]
fn a_run_that_waits_is_not_sent_to_a_host_from_the_form(cx: &mut TestAppContext) {
    let mut it = open_with_run(("update orders", true), cx);
    it.change_host();
    it.database.is_slow.send_replace(false);
    it.wait_for_rows(&["shop*", "(Empty)"]);
    assert_eq!(it.database.sources(), [""; 0]);

    it.cx.simulate_keystrokes("cmd-1");
    enable_console_writes(it.cx);
    it.cx.simulate_keystrokes("shift-cmd-enter");
    it.wait_for(
        |it| it.database.sources(),
        &vec!["update orders".to_owned()],
    );
}

#[gpui::test]
fn a_new_host_from_the_form_stops_a_run_and_a_new_name_does_not(cx: &mut TestAppContext) {
    let mut it = open_with_run(("wait", false), cx);
    it.wait_for(|it| it.database.sources(), &vec!["wait".to_owned()]);
    it.cx.simulate_keystrokes("cmd-e cmd-a");
    it.cx.simulate_input("orders");
    it.cx.simulate_keystrokes("cmd-enter");
    it.wait_for_rows(&["orders*", "(Empty)"]);
    let cancelled = |it: &mut Opened<'_>| *it.database.cancelled.lock().unwrap();
    assert_eq!(cancelled(&mut it), 0);

    it.change_host();
    it.wait_for(cancelled, &1);
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}

/// The database file and what `SQLite` keeps next to it.
fn written_in(folder: &Path) -> Vec<u8> {
    let files = fs::read_dir(folder).unwrap().map(|it| it.unwrap().path());
    files
        .filter(|path| path.is_file())
        .flat_map(|path| fs::read(path).unwrap())
        .collect()
}

#[gpui::test]
fn a_password_is_not_in_the_database_file(cx: &mut TestAppContext) {
    let world = World::with_urls(vec![]);
    let folder = world.folder.path().to_owned();
    let mut it = open_on(world, "", cx);
    let refuses = |it: &Opened<'_>, error| *it.database.refuses.lock().unwrap() = error;

    refuses(&it, Some(EngineError::SignInRefused));
    it.form_from("cmd-n");
    it.paste(URL);
    it.cx.simulate_keystrokes(&["tab"; TO_TEST].join(" "));
    press_and_release(it.cx, "enter");
    it.wait_for(Opened::used_passwords, &1);
    it.cx.simulate_keystrokes("cmd-enter");
    it.wait_for(|it| matches!(it.statuses()[..], [Status::Failed(_)]), &true);
    refuses(&it, None);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["shop*", "(Empty)"]);
    it.cx.simulate_keystrokes("cmd-d");
    it.wait_for_outline("shop\nshop copy");

    let written = written_in(&folder);
    assert!(holds(&written, "localhost"));
    assert!(!holds(&written, PASSWORD));
}

/// Runs the other tests of this file as a program, because a test cannot read its own output.
#[test]
fn a_password_is_never_printed() {
    let this = "a_password_is_never_printed";
    let output = Command::new(env::current_exe().unwrap())
        .args(["shell::tests::connections::form", "--nocapture"])
        .args(["--skip", this])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(holds(&output.stdout, "4 passed"));
    assert!(
        ![output.stdout, output.stderr]
            .iter()
            .any(|printed| holds(printed, PASSWORD))
    );
}
