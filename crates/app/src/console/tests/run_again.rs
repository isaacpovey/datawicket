//! Run pressed again, or the place changed, while a run that may change data is still going.

use datawicket_core::engine::{EngineError, Stop};
use datawicket_runtime::ConnectionError;

use super::{
    super::{AskError, database::Place, problem::Problem},
    *,
};
use crate::test_world::{connection, script_connection};

impl Open<'_> {
    /// Leaves it running.
    #[track_caller]
    pub(super) fn start(&mut self, text: &'static str) {
        self.write(text);
        self.run_all();
        self.wait_until_sent(text);
    }

    pub(super) fn press_run_on(&mut self, text: &'static str) {
        self.write(text);
        self.run_all();
    }

    pub(super) fn problem(&mut self) -> Option<Problem> {
        self.console
            .read_with(self.cx, |console, _| console.problem.clone())
    }

    fn has_unconfirmed_stop(&mut self) -> bool {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            matches!(
                shown.results.ending,
                Some(Ending::Failed(AskError::Connection(
                    ConnectionError::Engine(EngineError::StopUnconfirmed(Stop::Cancelled))
                )))
            )
        })
    }

    /// The outcome is there after this, but the tab has not looked yet.
    #[track_caller]
    pub(super) fn look_away_until_it_ended(&mut self) {
        let next_job = self.console.read_with(self.cx, |console, _| {
            let runner = &console.link.as_ref().unwrap().runner;
            runner.prepare(Prepare {
                source: Arc::default(),
                schema: None,
                cancel: CancellationToken::new(),
            })
        });
        // It is refused in a tab whose connection is gone.
        drop(self.world.block_on(next_job).unwrap());
    }

    /// Wherever it is on screen.
    fn says(&mut self) -> Option<Problem> {
        self.console.read_with(self.cx, |console, _| {
            let failure = console
                .shown
                .as_ref()
                .and_then(|shown| shown.failure.clone());
            console.problem.clone().or(failure)
        })
    }

    /// Of the last run, which a script shows with its results.
    pub(super) fn failure(&mut self) -> Option<Problem> {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            match shown.script {
                Some(_) => shown.failure.clone(),
                None => console.problem.clone(),
            }
        })
    }

    fn ending(&mut self) -> Ending {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref().unwrap();
            shown.results.ending.clone().unwrap()
        })
    }

    /// Whether it asked for a folder.
    pub(super) fn export(&mut self) -> bool {
        self.console.update_in(self.cx, |console, window, cx| {
            console.export((&crate::grid::Csv, Subject::EveryRow), (window, cx));
        });
        self.cx.run_until_parked();
        self.cx.did_prompt_for_new_path()
    }

    /// Or until it is over.
    #[track_caller]
    pub(super) fn wait_until_it_started(&mut self) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, _| {
                let shown = console.shown.as_ref();
                console.work.is_none() || shown.is_some_and(|shown| shown.finished.is_none())
            })
        });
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
fn nothing_follows_a_change_however_it_ended(cx: &mut TestAppContext) {
    let changes = [
        ("insist", "insist"),
        ("linger", "linger"),
        ("spoil", "spoil"),
        ("ignore cancel", "ignore cancel"),
        ("update orders; wait", "wait"),
        ("select 1; linger", "linger"),
    ];
    for connection in [connection, script_connection] {
        for (text, last) in changes {
            let world = World::of(vec![connection(Environment::Development)]);
            let mut open = open_writable(&world, text, cx);
            open.run_all();
            open.wait_until_sent(last);
            open.press_run_on("find users");
            open.wait_for_end();
            assert_eq!(open.ran().last().unwrap(), last, "{text}");
            let ending = open.ending();
            assert_eq!(open.says(), Some(Problem::next_did_not_start(&ending)));

            open.run_all();
            open.wait_for_end();
            assert_eq!(open.ran().last().unwrap(), "find users", "{text}");
            assert_eq!(open.says(), None, "{text}");
        }
    }
}

#[gpui::test]
fn the_last_of_several_presses_runs_once_after_a_run_that_only_read(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "", cx);
    open.start("dawdle");
    world.database.is_slow.send_replace(true);
    for text in ["select 2", "select 3", "select 4"] {
        open.press_run_on(text);
    }
    open.cx.run_until_parked();
    assert!(open.follows_a_run());
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert_eq!(open.ran(), ["dawdle", "select 4"]);
    assert_eq!(open.cell_count(), 3);
    assert_eq!(open.says(), None);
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
        assert_eq!(open.says(), None);
    }
}

#[gpui::test]
fn a_change_that_was_cancelled_is_not_a_problem(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "", cx);
    open.start("linger");
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    assert_eq!(open.says(), None);
    open.change_environment(Environment::Staging);
    assert_eq!(open.problem(), None);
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
        let mut open = open_writable(&world, "", cx);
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
    let mut open = open_writable(&world, "", cx);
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
    let mut open = open_writable(&world, "", cx);
    open.start("linger");
    world.database.is_slow.send_replace(true);
    open.choose_database("activity");
    assert!(!open.is_working(), "the switch does not wait");
    let problem = open.problem().unwrap();
    assert_ne!(problem, Problem::place_changed(Place::Database));
    world.database.is_slow.send_replace(false);
    open.wait_until_writes_ended();
}

#[gpui::test]
fn a_run_that_never_left_is_not_said_to_go_on(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "update orders", cx);
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    open.change_environment(Environment::Staging);
    assert_eq!(open.problem(), Some(Problem::connection_changed()));
}

#[gpui::test]
fn an_outcome_that_nobody_read_yet_still_counts(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Development)]);
    let mut open = open_writable(&world, "", cx);
    open.start("ignore cancel");
    open.console
        .update(open.cx, |console, cx| console.cancel(cx));
    open.look_away_until_it_ended();
    open.choose_database("activity");
    let warning = Problem::place_changed(Place::Database).may_still_change_data();
    assert_eq!(open.problem(), Some(warning));
}

#[gpui::test]
fn changed_settings_keep_the_warning_that_was_on_screen(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "", cx);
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
fn the_warning_stays_until_something_new_starts(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    open.export();
    open.start("ignore cancel");
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    let warning = open.says();
    assert!(warning.is_some());

    open.press_run_on("  ");
    open.wait_for_end();
    assert_eq!(open.says(), warning, "nothing ran");

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rows.csv");
    open.cx.simulate_new_path_selection(|_| Some(path.clone()));
    open.wait_for_end();
    assert!(path.exists());
    assert_eq!(open.says(), warning, "an export is no new run");

    open.change_environment(Environment::Staging);
    let changed = Problem::connection_changed().may_still_change_data();
    assert_eq!(open.problem(), Some(changed));
    open.press_run_on("select 2");
    open.wait_for_end();
    assert_eq!(open.says(), None);
}

#[gpui::test]
fn a_run_that_fails_before_it_starts_keeps_the_warning(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        let world = World::of(vec![connection(Environment::Development)]);
        let mut open = open_writable(&world, "refuse this", cx);
        open.run_all();
        open.wait_for_end();
        let refused = open.failure().unwrap();

        open.start("ignore cancel");
        open.cx.simulate_keystrokes("cmd-.");
        open.wait_for_end();
        for _ in 0..2 {
            open.press_run_on("refuse this");
            open.wait_for_end();
            let warning = refused.clone().may_still_change_data();
            assert_eq!(open.failure(), Some(warning));
        }

        open.press_run_on("find users");
        open.wait_for_end();
        assert_eq!(open.failure(), None);
    }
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
            let mut open = open_writable(&world, "", cx);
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
        let mut open = open_writable(&world, "update orders", cx);
        open.run_all();
        open.wait_for_end();
        leave(&mut open);
        assert!(!open.has_problem(), "it is over");
    }
}

#[gpui::test]
fn an_export_does_not_end_a_run_that_may_change_data(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    assert!(open.export());
    open.start("insist");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rows.csv");
    open.cx.simulate_new_path_selection(|_| Some(path.clone()));
    open.cx.run_until_parked();
    assert!(open.follows_a_run(), "the folder was chosen too late");
    assert!(!open.export());
    open.press_run_on("select 2");
    open.wait_for_end();
    assert!(open.says().is_some());
    assert!(!path.exists());
}
