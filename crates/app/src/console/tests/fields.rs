//! What the editor says about the fields of documents, which are only known from samples.

use datawicket_core::catalog::ObjectRef;
use gpui_component::highlighter::DiagnosticSeverity;

use super::*;
use crate::{
    complete::{Known, mongo::tests::activity},
    sidebar::person,
    test_world::script_connection,
};

const DEVELOPMENT: Environment = Environment::Development;

fn with_activity(connections: usize) -> World {
    let connections = (0..connections).map(|_| {
        let mut connection = script_connection(DEVELOPMENT);
        connection.target.database = Some(activity::DATABASE.to_owned());
        connection
    });
    let world = World::of(connections.collect());
    *world.database.names.lock().unwrap() = Some(activity::names());
    *world.database.samples.lock().unwrap() = activity::sampled(1_000);
    world
}

impl Open<'_> {
    /// Nothing opens a connection before the first run.
    #[track_caller]
    fn connect_to_activity(&mut self) {
        self.write("find users");
        self.run_all();
        self.wait_for_end();
        self.wait_for_names();
    }

    #[track_caller]
    fn wait_for_names(&mut self) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, cx| {
                let names = console.link.as_ref().unwrap().names.read(cx);
                match &names.known {
                    Known::Sql(_) => false,
                    Known::Script { catalog, .. } => catalog.databases().next().is_some(),
                }
            })
        });
    }

    fn sampled(&self) -> Vec<ObjectRef> {
        self.world.database.sampled.lock().unwrap().clone()
    }

    #[track_caller]
    fn wait_until_sampled(&mut self, count: usize) {
        let database = &self.world.database;
        wait_until(self.cx, |_| database.sampled.lock().unwrap().len() == count);
    }

    #[track_caller]
    fn wait_for_suggestion(&mut self, label: &str) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, cx| {
                let list = console.completion.read(cx).list();
                list.is_some_and(|list| list.found.iter().any(|it| it.label == label))
            })
        });
    }

    fn selected(&mut self) -> String {
        self.console.read_with(self.cx, |console, cx| {
            let list = console.completion.read(cx).list().unwrap();
            list.found[list.selected].label.clone()
        })
    }

    /// What is underlined, and how.
    fn underlined(&mut self) -> Vec<(String, DiagnosticSeverity)> {
        self.console.read_with(self.cx, |console, cx| {
            let text = console.text(cx).to_string();
            let diagnostics = console.editor.read(cx).diagnostics().unwrap();
            let lines = diagnostics.iter();
            lines
                .map(|it| (text[it.range.clone()].to_owned(), it.severity))
                .collect()
        })
    }

    #[track_caller]
    fn wait_until_underlined(&mut self, expected: &[(&str, DiagnosticSeverity)]) {
        let expected = expected
            .iter()
            .map(|(text, severity)| ((*text).to_owned(), *severity));
        let expected: Vec<_> = expected.collect();
        for _ in 0..1_000 {
            if self.underlined() == expected {
                return;
            }
            self.pass_time();
        }
        assert_eq!(self.underlined(), expected);
    }

    fn pass_time(&mut self) {
        self.cx.executor().advance_clock(Duration::from_millis(600));
        self.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[gpui::test]
fn typing_samples_a_collection_once_and_suggests_its_fields(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    for typed in ["db.users.find({ em", "db.users.find({ 'plan.ti"] {
        open.write("");
        for letter in typed.chars() {
            open.cx.simulate_input(&letter.to_string());
        }
        open.wait_for_list();
    }
    let note = open.console.read_with(open.cx, |console, cx| {
        console.completion.read(cx).list().unwrap().note.clone()
    });
    assert!(note.is_some());
    open.cx.simulate_keystrokes("tab");
    assert!(open.text().starts_with("db.users.find({ 'plan.tier'"));
    assert_eq!(open.sampled(), [activity::collection("activity", "users")]);
}

#[gpui::test]
fn a_sample_that_failed_is_not_asked_for_with_every_key(cx: &mut TestAppContext) {
    let world = with_activity(1);
    world.database.samples.lock().unwrap().clear();
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    open.write("");
    for typed in ["db.users.find({ e", "m", "a"] {
        open.cx.simulate_input(typed);
        open.wait_until_sampled(1);
        open.pass_time();
    }
    assert_eq!(open.sampled().len(), 1);
    assert_eq!(open.suggested(), None);
}

#[gpui::test]
fn typing_never_opens_a_connection(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    let connections = open
        .console
        .read_with(open.cx, |it, _| it.services.connections.clone());
    connections.close(person(world.connections[0].id));
    open.write("");
    // The names are still known, but the fields would have to come from the server.
    assert_eq!(open.type_and_wait("db.us")[0], "users");
    open.write("");
    open.cx.simulate_input("db.users.find({ em");
    for _ in 0..5 {
        open.pass_time();
    }
    assert!(open.sampled().is_empty());
    assert_eq!(*world.database.connects.lock().unwrap(), 1);
}

#[gpui::test]
fn fields_that_come_late_do_not_move_the_selection(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    world.database.holds_samples.send_replace(true);
    open.write("db.users.find({ ");
    open.cx.simulate_keystrokes("ctrl-space");
    assert!(!open.wait_for_list().contains(&"email".to_owned()));
    open.cx.simulate_keystrokes("down down");
    let selected = open.selected();

    world.database.holds_samples.send_replace(false);
    open.wait_for_suggestion("email");
    assert_ne!(open.wait_for_list()[2], selected);
    assert_eq!(open.selected(), selected);
    open.cx.simulate_keystrokes("enter");
    assert!(open.text().contains(&selected));
}

#[gpui::test]
fn a_list_that_was_waiting_for_fields_opens_unless_it_is_too_late(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    world.database.holds_samples.send_replace(true);
    for collection in ["users", "carts"] {
        open.write("");
        open.cx
            .simulate_input(&format!("db.{collection}.findOne()._"));
        open.cx.run_until_parked();
        assert_eq!(open.suggested(), None);
    }
    world.database.holds_samples.send_replace(false);
    assert_eq!(open.wait_for_list(), ["_id"]);

    world.database.holds_samples.send_replace(true);
    open.write("");
    open.cx
        .simulate_input("db.getSiblingDB('archive').orders.findOne()._");
    open.wait_until_sampled(3);
    open.cx.simulate_keystrokes("left");
    world.database.holds_samples.send_replace(false);
    open.pass_time();
    assert_eq!(open.suggested(), None);
}

#[gpui::test]
fn names_that_come_with_a_run_open_no_list(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.cx.simulate_input("db.us");
    open.cx.run_until_parked();
    assert_eq!(open.suggested(), None);
    open.run_all();
    open.wait_for_end();
    open.wait_for_names();
    open.cx.run_until_parked();
    assert_eq!(open.suggested(), None);
}

#[gpui::test]
fn what_is_suggested_follows_the_chosen_database(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    let choose = |open: &mut Open<'_>, name: &str| {
        open.console.update(open.cx, |console, cx| {
            console.choose_database(name.to_owned(), cx);
        });
    };
    world.database.holds_samples.send_replace(true);
    open.write("");
    open.cx.simulate_input("db.users.find({ em");
    open.wait_until_sampled(1);
    choose(&mut open, "archive");
    world.database.holds_samples.send_replace(false);
    for _ in 0..5 {
        open.pass_time();
    }
    assert_eq!(open.suggested(), None);

    open.write("");
    assert_eq!(open.type_and_wait("db.or")[0], "orders");
    open.write("");
    open.type_and_wait("db.orders.find({ pa");
    let orders = activity::collection("archive", "orders");
    assert_eq!(open.sampled().last(), Some(&orders));
    choose(&mut open, "activity");
    assert_eq!(open.suggested(), None);
}

#[gpui::test]
fn a_field_that_was_never_seen_is_underlined_as_a_hint(cx: &mut TestAppContext) {
    const HINT: (&str, DiagnosticSeverity) = ("emial", DiagnosticSeverity::Hint);
    let world = with_activity(2);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    let script = "fail (nme);\ndb.users.find({ emial: 1 })";
    open.write(script);
    open.wait_until_underlined(&[HINT]);

    // An error does not take it away.
    open.run_all();
    open.wait_for_end();
    open.wait_until_underlined(&[("fail (nme);", DiagnosticSeverity::Error), HINT]);
    open.cx.simulate_input(" ");
    assert_eq!(open.underlined(), []);
    open.wait_until_underlined(&[HINT]);

    open.console.update(open.cx, |console, cx| {
        console.choose_database("archive".to_owned(), cx);
    });
    open.cx.run_until_parked();
    assert_eq!(open.underlined(), []);
    open.console.update(open.cx, |console, cx| {
        console.choose_database("activity".to_owned(), cx);
    });
    open.wait_until_underlined(&[HINT]);
    let second = world.connections[1].id;
    open.console
        .update(open.cx, |console, cx| console.switch_to(second, cx));
    open.cx.run_until_parked();
    assert_eq!(open.underlined(), []);
}

#[gpui::test]
fn a_name_has_no_hint_until_the_cursor_leaves_it(cx: &mut TestAppContext) {
    let world = with_activity(1);
    let mut open = open(&world, "", cx);
    open.connect_to_activity();
    open.write("");
    open.cx.simulate_input("db.users.findOne().emial");
    open.wait_until_sampled(1);
    for _ in 0..5 {
        open.pass_time();
    }
    assert_eq!(open.underlined(), []);
    open.cx.simulate_keystrokes("home");
    open.wait_until_underlined(&[("emial", DiagnosticSeverity::Hint)]);
}
