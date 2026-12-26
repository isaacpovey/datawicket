//! Run pressed again, or the place changed, while a run that may change data is still going.

use std::sync::Arc;

use datawicket_core::engine::{EngineError, Stop};
use datawicket_runtime::ConnectionError;
use tokio_util::sync::CancellationToken;

use super::{
    super::{problem::Problem, run_error::RunError, runner::Prepare},
    *,
};
use crate::test_world::{connection, script_connection};

impl Open<'_> {
    /// Leaves it running.
    #[track_caller]
    fn start(&mut self, text: &'static str) {
        self.write(text);
        self.run_all();
        self.wait_until_sent(text);
    }

    fn press_run_on(&mut self, text: &'static str) {
        self.write(text);
        self.run_all();
    }

    fn said(&mut self) -> Option<String> {
        self.console
            .read_with(self.cx, |console, _| console.said.clone())
    }

    fn problem(&mut self) -> Option<Problem> {
        self.console
            .read_with(self.cx, |console, _| console.problem.clone())
    }

    fn has_unconfirmed_stop(&mut self) -> bool {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            matches!(
                shown.results.ending,
                Some(Ending::Failed(RunError::Connection(
                    ConnectionError::Engine(EngineError::StopUnconfirmed(Stop::Cancelled))
                )))
            )
        })
    }

    /// The outcome is there after this, but the tab has not looked yet.
    #[track_caller]
    fn cancel_and_look_away(&mut self) {
        let next_job = self.console.update(self.cx, |console, cx| {
            console.cancel(cx);
            let runner = &console.link.as_ref().unwrap().runner;
            runner.dangers(Prepare {
                source: Arc::default(),
                cancel: CancellationToken::new(),
            })
        });
        self.world.block_on(next_job).unwrap().unwrap();
    }

    fn why_nothing_follows(&mut self) -> Option<Problem> {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            shown.failure.clone().or(console.problem.clone())
        })
    }

    fn follows_a_run(&mut self) -> bool {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            console.work.is_some() && shown.finished.is_none()
        })
    }

    #[track_caller]
    fn wait_until_writes_ended(&mut self) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, _| !console.writes.are_running())
        });
    }
}

#[gpui::test]
fn nothing_follows_a_change_that_may_still_happen(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        let world = World::of(vec![connection(Environment::Development)]);
        let mut open = open(&world, "", cx);
        open.start("ignore cancel");
        open.press_run_on("find users");
        open.wait_for_end();
        assert!(open.has_unconfirmed_stop());
        assert_eq!(open.ran(), ["ignore cancel"]);

        open.run_all();
        open.wait_for_end();
        assert_eq!(open.ran(), ["ignore cancel", "find users"]);
    }
}

#[gpui::test]
fn the_last_of_several_presses_runs_once_after_the_change_stopped(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.start("linger");
    world.database.is_slow.send_replace(true);
    for text in ["select 2", "select 3", "select 4"] {
        open.press_run_on(text);
    }
    open.cx.run_until_parked();
    assert!(open.follows_a_run());
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert_eq!(open.ran(), ["linger", "select 4"]);
    assert_eq!(open.cell_count(), 3);
    assert_eq!(open.said(), None, "nothing came of the first one");
}

#[gpui::test]
fn what_the_run_before_changed_is_said_beside_the_next_result(cx: &mut TestAppContext) {
    for (text, last) in [("insist", "insist"), ("update orders; wait", "wait")] {
        let world = World::new(&[Environment::Development]);
        let mut open = open(&world, text, cx);
        open.run_all();
        open.wait_until_sent(last);
        open.press_run_on("select 2");
        open.wait_for_end();
        assert_eq!(open.ran().last().unwrap(), "select 2", "{text}");
        assert!(open.said().is_some(), "{text}");

        open.run_all();
        open.wait_for_end();
        assert_eq!(open.said(), None, "{text}");
    }
}

#[gpui::test]
fn a_run_that_only_read_never_holds_up_the_next(cx: &mut TestAppContext) {
    for environment in [Environment::Production, Environment::Development] {
        let world = World::new(&[environment]);
        let mut open = open(&world, "", cx);
        open.start("ignored cancel");
        open.press_run_on("select 2");
        open.wait_for_end();
        assert_eq!(open.ran(), ["ignored cancel", "select 2"]);
        assert_eq!(open.said(), None);
        assert!(!open.has_problem());
    }
}

#[gpui::test]
fn cancelling_also_drops_the_run_that_waits(cx: &mut TestAppContext) {
    fn cancel(open: &mut Open<'_>) {
        open.cx.simulate_keystrokes("cmd-.");
    }
    fn make_read_only(open: &mut Open<'_>) {
        open.toggle_access();
    }
    for stop in [cancel, make_read_only] {
        let world = World::new(&[Environment::Development]);
        let mut open = open(&world, "", cx);
        open.start("linger");
        world.database.is_slow.send_replace(true);
        open.press_run_on("select 2");
        stop(&mut open);
        world.database.is_slow.send_replace(false);
        open.wait_for_end();
        assert_eq!(open.ran(), ["linger"]);
    }
}

#[gpui::test]
fn changed_settings_say_that_a_change_may_still_happen(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.start("linger");
    world.database.is_slow.send_replace(true);
    open.change_environment(Environment::Staging);
    assert!(!open.is_working(), "the switch does not wait");
    let problem = open.problem().unwrap();
    assert_ne!(problem, Problem::connection_changed());
    open.change_environment(Environment::Development);
    assert_eq!(open.problem(), Some(problem), "it still may");
    world.database.is_slow.send_replace(false);
    open.wait_until_writes_ended();
}

#[gpui::test]
fn another_database_says_that_a_change_may_still_happen(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Development)]);
    let mut open = open(&world, "", cx);
    open.start("linger");
    world.database.is_slow.send_replace(true);
    open.choose_database("activity");
    assert!(!open.is_working(), "the switch does not wait");
    let problem = open.problem().unwrap();
    assert_ne!(problem, Problem::database_changed());
    world.database.is_slow.send_replace(false);
    open.wait_until_writes_ended();
}

#[gpui::test]
fn a_run_that_never_left_is_not_said_to_go_on(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "update orders", cx);
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    open.change_environment(Environment::Staging);
    assert_eq!(open.problem(), Some(Problem::connection_changed()));
}

#[gpui::test]
fn nothing_follows_a_change_that_stays_although_it_was_cancelled(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        let world = World::of(vec![connection(Environment::Development)]);
        let mut open = open(&world, "", cx);
        open.start("keep");
        open.press_run_on("find users");
        open.wait_for_end();
        assert_eq!(open.ran(), ["keep"]);
        assert!(open.why_nothing_follows().is_some());

        open.run_all();
        open.wait_for_end();
        assert_eq!(open.ran(), ["keep", "find users"]);
        assert_eq!(open.why_nothing_follows(), None);
    }
}

#[gpui::test]
fn an_outcome_that_nobody_read_yet_still_counts(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Development)]);
    let mut open = open(&world, "", cx);
    open.start("ignore cancel");
    open.cancel_and_look_away();
    open.choose_database("activity");
    let warning = Problem::database_changed().may_still_change_data();
    assert_eq!(open.problem(), Some(warning));
}

#[gpui::test]
fn changed_settings_keep_the_warning_that_was_on_screen(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.start("ignore cancel");
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    assert!(open.has_unconfirmed_stop());
    let warning = Problem::connection_changed().may_still_change_data();
    for environment in [Environment::Staging, Environment::Development] {
        open.change_environment(environment);
        assert_eq!(open.problem(), Some(warning.clone()));
    }

    open.press_run_on("select 1");
    open.wait_for_end();
    open.change_environment(Environment::Staging);
    assert_eq!(open.problem(), None, "a new run looked past it");
}

#[gpui::test]
fn leaving_a_connection_says_that_a_change_may_still_happen(cx: &mut TestAppContext) {
    fn switch(open: &mut Open<'_>) {
        let other = open.world.connections[1].id;
        open.switch_to(other);
    }
    fn delete(open: &mut Open<'_>) {
        open.delete_connection();
    }
    for leave in [switch, delete] {
        for text in ["linger", "ignore cancel"] {
            let world = World::new(&[Environment::Development, Environment::Staging]);
            let mut open = open(&world, "", cx);
            open.start(text);
            world.database.is_slow.send_replace(true);
            if text != "linger" {
                open.cx.simulate_keystrokes("cmd-.");
                open.wait_for_end();
            }
            leave(&mut open);
            assert!(!open.is_working(), "it does not wait");
            assert!(open.has_problem(), "{text}");
            world.database.is_slow.send_replace(false);
            open.wait_until_writes_ended();
        }
        let world = World::new(&[Environment::Development, Environment::Staging]);
        let mut open = open(&world, "update orders", cx);
        open.run_all();
        open.wait_for_end();
        leave(&mut open);
        assert!(!open.has_problem(), "it is over");
    }
}

#[gpui::test]
fn an_export_does_not_end_a_run_that_may_change_data(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    let export = |open: &mut Open<'_>| {
        open.console.update_in(open.cx, |console, window, cx| {
            console.export((&crate::grid::Csv, Subject::EveryRow), (window, cx));
        });
        open.cx.run_until_parked();
        open.cx.did_prompt_for_new_path()
    };
    assert!(export(&mut open));
    open.start("insist");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rows.csv");
    open.cx.simulate_new_path_selection(|_| Some(path.clone()));
    open.cx.run_until_parked();
    assert!(open.follows_a_run(), "the folder was chosen too late");
    assert!(!export(&mut open));
    open.press_run_on("select 2");
    open.wait_for_end();
    assert!(open.said().is_some());
    assert!(!path.exists());
}
