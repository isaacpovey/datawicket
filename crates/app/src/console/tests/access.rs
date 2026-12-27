//! What may be sent, and when a person is asked first.

use super::{super::problem::Problem, *};
use crate::test_world::{connection, script_connection};

#[gpui::test]
fn production_starts_read_only_and_allows_writes_only_after_a_click(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "update orders", cx);
    open.run_all();
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
    assert!(open.has_problem());

    open.toggle_access();
    open.run_all();
    open.say_yes();
    open.wait_for_end();
    let ran = world.database.ran.lock().unwrap().clone();
    assert_eq!(ran, [("update orders".to_owned(), false)]);
}

#[gpui::test]
fn switching_connections_always_resets_write_access(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Production]);
    let mut open = open(&world, "", cx);
    let [development, production] = [0, 1].map(|index| world.connections[index].id);
    open.switch_to(production);
    assert_eq!(open.access(), Some(Access::ReadOnly));
    open.toggle_access();
    assert_eq!(open.access(), Some(Access::Writable));
    open.switch_to(development);
    assert_eq!(open.access(), Some(Access::ReadOnly));
    open.switch_to(production);
    assert_eq!(open.access(), Some(Access::ReadOnly));
}

#[gpui::test]
fn writes_are_allowed_anew_after_the_environment_changes(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "", cx);
    open.change_environment(Environment::Production);
    assert_eq!(open.access(), Some(Access::ReadOnly));
    open.toggle_access();
    assert_eq!(open.access(), Some(Access::Writable));
    open.change_environment(Environment::Staging);
    open.change_environment(Environment::Production);
    assert_eq!(open.access(), Some(Access::ReadOnly));
}

#[gpui::test]
fn a_run_that_waits_for_its_connection_is_not_sent_once_writes_are_taken_away(
    cx: &mut TestAppContext,
) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "select 1; update orders", cx);
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    open.toggle_access();
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
}

#[gpui::test]
fn the_tab_is_not_called_read_only_while_a_write_is_stopping(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "linger", cx);
    open.run_all();
    open.wait_until_sent("linger");
    world.database.is_slow.send_replace(true);
    open.toggle_access();
    assert!(open.is_stopping_writes());
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert!(!open.is_stopping_writes());
    assert_eq!(open.access(), Some(Access::ReadOnly));
    assert_eq!(*world.database.cancelled.lock().unwrap(), 1);
}

#[gpui::test]
fn taking_writes_away_closes_the_question_without_a_yes(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop table orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_question();
    open.toggle_access();
    open.wait_until_question_is_gone();
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
}

#[gpui::test]
fn a_run_planned_before_its_connection_changed_is_not_sent(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "update orders", cx);
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    open.change_environment(Environment::Production);
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
    assert!(open.has_problem());
}

#[gpui::test]
fn a_run_is_not_sent_after_a_change_that_the_window_has_not_seen(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "update orders", cx);
    world.database.is_slow.send_replace(true);
    open.run_all();
    open.cx.run_until_parked();
    world.save(Connection {
        environment: Environment::Production,
        ..world.connections[0].clone()
    });
    world.database.is_slow.send_replace(false);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(open.ran(), [""; 0]);
    open.wait_for_end();
    assert!(open.has_problem());
}

#[gpui::test]
fn why_nothing_ran_is_still_there_once_the_window_sees_the_change(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "update orders", cx);
    open.console.update(open.cx, |console, _| {
        console.problem = Some(Problem::connection_changed());
    });
    open.change_environment(Environment::Production);
    assert!(open.has_problem());
}

#[gpui::test]
fn a_new_name_changes_nothing_about_a_run(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop table orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_question();
    world.save(Connection {
        name: "shop 2".to_owned(),
        ..world.connections[0].clone()
    });
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, cx| {
            console.connection(cx).unwrap().face.name == "shop 2"
        })
    });
    open.cx.simulate_keystrokes("tab");
    press_and_release(open.cx, "enter");
    open.wait_for_end();
    assert_eq!(open.ran(), ["drop table orders"]);
    assert_eq!(open.access(), Some(Access::Writable));
}

/// The tab has the name of the new one.
#[gpui::test]
fn rows_leave_with_the_connection_they_came_from(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        let world = World::of(vec![connection(Environment::Development)]);
        let mut open = open(&world, "select 1", cx);
        let run = |open: &mut Open| {
            open.run_all();
            open.wait_for_end();
            assert!(open.shows_results());
        };
        run(&mut open);
        let mut changed = world.connections[0].clone();
        changed.target.hosts[0].host = "elsewhere".to_owned();
        world.save(changed);
        let console = open.console.clone();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, _| console.shown.is_none())
        });

        run(&mut open);
        let saved = ConnectionStore::new(world.store.clone());
        world
            .block_on(saved.delete(world.connections[0].id))
            .unwrap();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, _| console.shown.is_none())
        });
    }
}

#[gpui::test]
fn a_yes_for_one_server_is_not_a_yes_for_another(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop table orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_question();
    let mut changed = world.connections[0].clone();
    changed.target.hosts[0].host = "elsewhere".to_owned();
    world.save(changed);
    open.wait_until_question_is_gone();
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
    assert_eq!(open.access(), Some(Access::ReadOnly));
}

#[gpui::test]
fn writes_allowed_in_one_tab_are_not_allowed_in_another(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut first = open(&world, "update orders", cx);
    let second = first.another_tab("update orders");
    first.toggle_access();
    second.update_in(first.cx, |console, window, cx| {
        assert_eq!(console.access(), Some(Access::ReadOnly));
        console.run(Scope::Everything, (window, cx));
    });
    wait_until(first.cx, |cx| {
        second.read_with(cx, |console, _| console.problem.is_some())
    });
    assert_eq!(first.ran(), [""; 0]);
}

#[gpui::test]
fn a_change_on_production_runs_only_after_a_yes(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop table orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_question();
    open.cx.simulate_keystrokes("escape");
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
    open.wait_until_question_is_gone();

    open.run_all();
    open.wait_for_question();
    press_and_release(open.cx, "enter");
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0], "Cancel has the focus");
    open.wait_until_question_is_gone();

    open.run_all();
    open.say_yes();
    open.wait_for_end();
    assert_eq!(open.ran(), ["drop table orders"]);
}

#[gpui::test]
fn routing_the_writer_override_is_local_to_one_tab_and_keeps_read_only(cx: &mut TestAppContext) {
    use crate::read_route::ReadRoute;
    use datawicket_core::connection::{Reader, ReaderSource};
    let mut connection = crate::test_world::connection(Environment::Production);
    connection.target.reader = Some(Reader {
        source: ReaderSource::Address(datawicket_core::connection::HostPort {
            host: "reader.example.com".to_owned(),
            port: 5432,
        }),
        fallback: false,
    });
    let world = World::of(vec![connection]);
    let mut it = open(&world, "select 1", cx);
    let other = it.another_tab("select 2");
    let mode = |console: &Console, _: &gpui::App| console.link.as_ref().unwrap().runner.reads;
    it.console.update(it.cx, Console::toggle_reads);
    assert_eq!(it.console.read_with(it.cx, mode), ReadRoute::Writer);
    assert_eq!(other.read_with(it.cx, mode), ReadRoute::Automatic);
    assert_eq!(it.access(), Some(Access::ReadOnly));
    it.run_all();
    it.wait_for_end();
    assert!(it.shows_results());
    it.console.update(it.cx, Console::toggle_reads);
    assert!(!it.shows_results());
    assert_eq!(it.console.read_with(it.cx, mode), ReadRoute::Automatic);
}

#[gpui::test]
fn sql_and_script_consoles_start_read_only_in_every_environment(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        for environment in [
            Environment::Development,
            Environment::Staging,
            Environment::Production,
        ] {
            let world = World::of(vec![connection(environment)]);
            let mut tab = open(&world, "update orders", cx);
            assert_eq!(tab.access(), Some(Access::ReadOnly));
            tab.run_all();
            tab.wait_for_end();
            assert!(tab.ran().is_empty());
        }
    }
}

#[gpui::test]
fn a_saved_read_only_connection_cannot_be_unlocked_in_a_tab(cx: &mut TestAppContext) {
    for connection in [connection, script_connection] {
        let mut saved = connection(Environment::Development);
        saved.read_only = true;
        let world = World::of(vec![saved]);
        let mut tab = open(&world, "update orders", cx);
        tab.toggle_access();
        assert_eq!(tab.access(), Some(Access::ReadOnly));
        tab.run_all();
        tab.wait_for_end();
        assert!(tab.ran().is_empty());
        assert_eq!(tab.failure(), Some(Problem::locked_connection()));
        tab.write("select 1");
        tab.run_all();
        tab.wait_for_end();
        assert_eq!(tab.ran(), ["select 1"]);
    }
}

#[gpui::test]
fn moving_the_reader_drops_results_and_write_access(cx: &mut TestAppContext) {
    use datawicket_core::connection::{Reader, ReaderSource};

    let world = World::new(&[Environment::Development, Environment::Development]);
    let mut writer = world.connections[0].clone();
    let mut reader = world.connections[1].clone();
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader.id),
        fallback: false,
    });
    world.save(writer);
    let mut tab = open_writable(&world, "select 1", cx);
    tab.run_all();
    tab.wait_for_end();
    assert!(tab.shows_results());
    reader.target.hosts[0].host = "moved.shop.example".to_owned();
    world.save(reader);
    let console = tab.console.clone();
    wait_until(tab.cx, |cx| {
        console.read_with(cx, |it, _| it.shown.is_none())
    });
    assert_eq!(tab.access(), Some(Access::ReadOnly));
}
