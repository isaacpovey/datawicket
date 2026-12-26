//! The server connection of a tab was replaced while it may have had a transaction open.

use super::{super::problem::Problem, *};
use crate::console::runner::session_key;

const OPENS: &str = "drop table orders";

impl Open<'_> {
    /// As when another tab loses it.
    pub(super) fn end_session(&mut self) {
        let key = session_key(&self.world.connections[0]);
        self.console.read_with(self.cx, |console, _| {
            console.services.connections.close(key);
        });
    }

    fn run_to_its_end(&mut self, text: &str) {
        self.write(text);
        self.run_all();
        self.wait_for_end();
    }
}

#[gpui::test]
fn a_tab_hears_of_its_new_connection_before_anything_runs_there(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.run_to_its_end(OPENS);
    open.end_session();
    open.run_to_its_end("update orders");
    assert!(open.has_problem());
    assert_eq!(open.ran(), [OPENS]);
    open.run_to_its_end("update orders");
    assert!(!open.has_problem());
    assert_eq!(open.ran(), [OPENS, "update orders"]);
}

#[gpui::test]
fn it_hears_so_instead_of_a_question_on_production(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, OPENS, cx);
    open.toggle_access();
    open.run_all();
    open.say_yes();
    open.wait_for_end();
    open.end_session();
    open.run_to_its_end("update orders");
    assert!(open.has_problem());
    open.run_all();
    open.say_yes();
    open.wait_for_end();
    assert!(!open.has_problem());
    assert_eq!(open.ran(), [OPENS, "update orders"]);
}

impl Open<'_> {
    /// Presses Run on a new connection, which refuses, and does not look at the answer.
    fn run_without_looking(&mut self, text: &str) {
        self.write(text);
        self.world.database.is_slow.send_replace(true);
        self.run_all();
        self.cx.run_until_parked();
        self.world.database.is_slow.send_replace(false);
        self.look_away_until_it_ended();
    }

    #[track_caller]
    fn assert_refused_once(&mut self) {
        self.wait_for_end();
        assert!(self.has_problem());
        let ran = self.ran();
        self.run_to_its_end("select 1");
        assert!(!self.has_problem());
        assert_eq!(self.ran().len(), ran.len() + 1);
    }
}

#[gpui::test]
fn a_second_press_does_not_run_what_was_refused(cx: &mut TestAppContext) {
    for environment in [Environment::Development, Environment::Production] {
        let world = World::new(&[environment]);
        let mut open = open(&world, OPENS, cx);
        if environment == Environment::Production {
            open.toggle_access();
        }
        open.run_all();
        if environment == Environment::Production {
            open.say_yes();
        }
        open.wait_for_end();
        open.end_session();
        open.run_without_looking("select 2");
        open.run_all();
        open.wait_for_end();
        assert_eq!(open.ran(), [OPENS]);
        open.assert_refused_once();
    }
}

#[gpui::test]
fn a_refusal_that_nobody_saw_comes_again(cx: &mut TestAppContext) {
    fn run_again(_: &mut Open<'_>) {}
    fn choose_schema(open: &mut Open<'_>) {
        open.choose_schema(Some("sales"));
    }
    for replace in [run_again, choose_schema] {
        let world = World::new(&[Environment::Development]);
        let mut open = open(&world, "", cx);
        open.run_to_its_end(OPENS);
        open.toggle_access();
        open.end_session();
        open.run_without_looking("select 2");
        replace(&mut open);
        open.run_all();
        open.wait_for_end();
        assert_eq!(open.ran(), [OPENS]);
        open.assert_refused_once();
    }
}

#[gpui::test]
fn an_export_that_could_not_make_its_file_does_not_hide_the_refusal(cx: &mut TestAppContext) {
    let folder = tempfile::TempDir::new().unwrap();
    for (name, is_shown) in [("orders.csv", true), ("missing/orders.csv", false)] {
        let world = World::new(&[Environment::Development]);
        let mut open = open(&world, "", cx);
        open.run_to_its_end(OPENS);
        open.run_to_its_end("select 1");
        open.end_session();
        assert!(open.export());
        let path = folder.path().join(name);
        open.cx.simulate_new_path_selection(|_| Some(path.clone()));
        open.wait_for_end();
        let is_refusal = open.problem() == Some(Problem::rows_left_behind());
        assert_eq!(is_refusal, is_shown, "{name}");
        if !is_shown {
            open.run_to_its_end("update orders");
        }
        assert_eq!(open.ran(), [OPENS, "select 1"], "{name}");
        open.assert_refused_once();
    }
}

/// The first one only reads, and its stop is not confirmed.
#[gpui::test]
fn a_commit_does_not_follow_a_run_that_lost_the_transaction(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.run_to_its_end(OPENS);
    open.start("ignored cancel");
    open.press_run_on("update orders");
    open.wait_for_end();
    assert_eq!(open.ran(), [OPENS, "ignored cancel"]);
    open.assert_refused_once();
}

#[gpui::test]
fn changed_settings_during_a_run_say_both(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.run_to_its_end(OPENS);
    open.start("wait");
    let said = Problem::connection_changed()
        .and_transaction_left()
        .may_still_change_data();
    for environment in [Environment::Staging, Environment::Development] {
        open.change_environment(environment);
        assert_eq!(open.problem(), Some(said.clone()));
    }
}

#[gpui::test]
fn changed_settings_say_that_a_transaction_may_be_gone(cx: &mut TestAppContext) {
    for (text, had_transaction) in [("update orders", false), (OPENS, true)] {
        let world = World::new(&[Environment::Development]);
        let mut open = open(&world, "", cx);
        open.run_to_its_end(text);
        let said = had_transaction.then(Problem::transaction_left);
        for environment in [Environment::Staging, Environment::Development] {
            open.change_environment(environment);
            assert_eq!(open.problem(), said, "{text}");
        }
        open.run_to_its_end("select 1");
        assert!(!open.has_problem());
        open.change_environment(Environment::Staging);
        assert!(!open.has_problem(), "it is said once");
    }
}
