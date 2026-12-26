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

/// The second press comes before the tab has looked at how the first one ended.
#[gpui::test]
fn a_second_press_does_not_run_what_was_refused(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.run_to_its_end(OPENS);
    open.end_session();
    open.write("update orders");
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    world.database.is_slow.send_replace(false);
    open.look_away_until_it_ended();
    open.run_all();
    open.wait_for_end();
    assert!(open.has_problem());
    assert_eq!(open.ran(), [OPENS]);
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
