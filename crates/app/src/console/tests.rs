use std::time::Duration;

use datawicket_core::connection::{Connection, ConnectionId, Environment, TabId};
use datawicket_store::Connections as ConnectionStore;
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use gpui_component::{Root, WindowExt};

use super::{Access, Console, Page, results::Ending, run::Scope};
use crate::{
    actions,
    shell::{SavedTab, TabKind},
    test_world::{World, press_and_release, wait_until},
};

struct Open<'a> {
    world: &'a World,
    console: Entity<Console>,
    tab: TabId,
    cx: &'a mut VisualTestContext,
}

fn open<'a>(world: &'a World, text: &str, cx: &'a mut TestAppContext) -> Open<'a> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let saved = SavedTab {
        connection: world.connections.first().map(|connection| connection.id),
        text: text.into(),
        ..SavedTab::new(TabKind::Console)
    };
    let tab = saved.id;
    let mut console = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let content = cx.new(|cx| Console::new(&saved, services, (window, cx)));
        content
            .read(cx)
            .editor
            .clone()
            .update(cx, |editor, cx| editor.focus(window, cx));
        console = Some(content.clone());
        Root::new(content, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    Open {
        world,
        console: console.unwrap(),
        tab,
        cx,
    }
}

impl Open<'_> {
    fn is_working(&mut self) -> bool {
        self.console
            .read_with(self.cx, |console, _| console.work.is_some())
    }

    #[track_caller]
    fn wait_for_end(&mut self) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, _| console.work.is_none())
        });
    }

    #[track_caller]
    fn wait_for_question(&mut self) {
        wait_until(self.cx, |cx| {
            cx.update(|window, cx| window.has_active_dialog(cx))
        });
    }

    /// A question that fades out still counts as open.
    #[track_caller]
    fn wait_until_question_is_gone(&mut self) {
        wait_until(self.cx, |cx| {
            cx.update(|window, cx| !window.has_active_dialog(cx))
        });
    }

    fn run_all(&mut self) {
        self.cx.simulate_keystrokes("shift-cmd-enter");
    }

    fn access(&mut self) -> Option<Access> {
        self.console
            .read_with(self.cx, |console, cx| console.access(cx))
    }

    fn toggle_access(&mut self) {
        self.console
            .update(self.cx, |console, cx| console.toggle_access(cx));
    }

    fn switch_to(&mut self, connection: ConnectionId) {
        self.console
            .update(self.cx, |console, cx| console.switch_to(connection, cx));
    }

    /// Of the first connection.
    #[track_caller]
    fn change_environment(&mut self, environment: Environment) {
        let changed = Connection {
            environment,
            ..self.world.connections[0].clone()
        };
        let saved = ConnectionStore::new(self.world.store.clone());
        self.world.block_on(saved.update(changed)).unwrap();
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, cx| {
                console.connection(cx).unwrap().environment == environment
            })
        });
    }

    fn ran(&self) -> Vec<String> {
        self.world.database.sources()
    }

    fn cell_count(&mut self) -> usize {
        self.console.read_with(self.cx, |console, cx| {
            console.grid().map_or(0, |grid| grid.read(cx).row_count(cx))
        })
    }

    #[track_caller]
    fn wait_until_sent(&mut self, source: &str) {
        let database = &self.world.database;
        wait_until(self.cx, |_| {
            database.sources().iter().any(|sent| sent == source)
        });
    }
}

#[gpui::test]
fn the_statement_under_the_cursor_runs_or_all_of_them(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1;\nselect 2;", cx);
    open.cx.simulate_keystrokes("cmd-down cmd-enter");
    open.wait_for_end();
    assert_eq!(open.ran(), ["select 2"]);
    assert_eq!(open.cell_count(), 3);

    open.run_all();
    open.wait_for_end();
    assert_eq!(open.ran()[1..], ["select 1", "select 2"]);
    open.console.read_with(open.cx, |console, _| {
        assert_eq!(console.shown.as_ref().unwrap().grids.len(), 2);
    });
}

#[gpui::test]
fn production_starts_read_only_and_allows_writes_only_after_a_click(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "update orders", cx);
    open.run_all();
    open.wait_for_end();
    assert_eq!(open.ran(), [""; 0]);
    assert!(
        open.console
            .read_with(open.cx, |console, _| console.problem.is_some())
    );

    open.toggle_access();
    open.run_all();
    open.wait_for_end();
    let ran = world.database.ran.lock().unwrap().clone();
    assert_eq!(ran, [("update orders".to_owned(), false)]);
}

#[gpui::test]
fn writes_on_production_are_allowed_anew_after_every_switch(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Production]);
    let mut open = open(&world, "", cx);
    let [development, production] = [0, 1].map(|index| world.connections[index].id);
    open.switch_to(production);
    assert_eq!(open.access(), Some(Access::ReadOnly));
    open.toggle_access();
    assert_eq!(open.access(), Some(Access::Writable));
    open.switch_to(development);
    assert_eq!(open.access(), Some(Access::Writable));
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
fn writes_allowed_in_one_tab_are_not_allowed_in_another(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut first = open(&world, "update orders", cx);
    let services = first
        .console
        .read_with(first.cx, |console, _| console.services.clone());
    let saved = SavedTab {
        connection: Some(world.connections[0].id),
        text: "update orders".into(),
        ..SavedTab::new(TabKind::Console)
    };
    let second = first
        .cx
        .update(|window, cx| cx.new(|cx| Console::new(&saved, services, (window, cx))));
    first.toggle_access();
    second.update_in(first.cx, |console, window, cx| {
        assert_eq!(console.access(cx), Some(Access::ReadOnly));
        console.run(Scope::Everything, (window, cx));
    });
    wait_until(first.cx, |cx| {
        second.read_with(cx, |console, _| console.problem.is_some())
    });
    assert_eq!(first.ran(), [""; 0]);
}

#[gpui::test]
fn cancelling_before_the_question_leaves_nothing_behind(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop slow", cx);
    open.toggle_access();
    open.run_all();
    wait_until(open.cx, |_| world.database.is_preparing());
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    wait_until(open.cx, |_| !world.database.is_preparing());
    open.console.read_with(open.cx, |console, _| {
        assert_eq!(console.problem, None);
        assert!(console.shown.is_none());
    });
}

#[gpui::test]
fn a_new_run_does_not_wait_for_what_the_one_before_was_preparing(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "drop slow;\ndrop table orders", cx);
    open.toggle_access();
    open.cx.simulate_keystrokes("cmd-up cmd-enter");
    wait_until(open.cx, |_| world.database.is_preparing());
    open.cx.simulate_keystrokes("cmd-down cmd-enter");
    open.wait_for_question();
    assert!(!world.database.is_preparing());
}

#[gpui::test]
fn results_that_another_run_cut_short_say_so(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1; wait", cx);
    open.run_all();
    open.wait_until_sent("wait");
    open.console.update_in(open.cx, |console, window, cx| {
        console
            .editor
            .update(cx, |editor, cx| editor.set_value(" ", window, cx));
        console.run(Scope::Statement, (window, cx));
    });
    open.wait_for_end();
    assert_eq!(open.cell_count(), 3);
    open.console.read_with(open.cx, |console, _| {
        let ending = &console.shown.as_ref().unwrap().results.ending;
        assert!(matches!(ending, Some(Ending::Cancelled)));
    });
}

#[gpui::test]
fn an_export_never_moves_to_another_connection(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Production]);
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("orders.csv");
    let mut open = open(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    open.console.update_in(open.cx, |console, window, cx| {
        console.export(&crate::grid::Csv, (window, cx));
    });
    open.cx.run_until_parked();
    open.switch_to(world.connections[1].id);
    open.cx.simulate_new_path_selection(move |_| Some(path));
    open.wait_for_end();
    assert_eq!(open.ran(), ["select 1"]);
    assert!(
        open.console
            .read_with(open.cx, |console, _| console.problem.is_some())
    );
}

#[gpui::test]
fn a_high_risk_statement_on_production_runs_only_after_a_yes(cx: &mut TestAppContext) {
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
    open.wait_for_question();
    open.cx.simulate_keystrokes("tab");
    press_and_release(open.cx, "enter");
    open.wait_for_end();
    assert_eq!(open.ran(), ["drop table orders"]);
}

#[gpui::test]
fn a_new_run_cancels_the_one_before(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "wait here;\nselect 2", cx);
    open.cx.simulate_keystrokes("cmd-up cmd-enter");
    open.wait_until_sent("wait here");
    open.cx.simulate_keystrokes("cmd-down cmd-enter");
    open.wait_until_sent("select 2");
    open.wait_for_end();
    assert_eq!(*world.database.cancelled.lock().unwrap(), 1);
    assert_eq!(open.cell_count(), 3);
}

#[gpui::test]
fn cancelling_keeps_the_rows_that_came(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1; wait", cx);
    open.run_all();
    open.wait_until_sent("wait");
    assert!(open.is_working());
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    assert_eq!(open.cell_count(), 3);
    open.console.read_with(open.cx, |console, _| {
        let ending = &console.shown.as_ref().unwrap().results.ending;
        assert!(matches!(ending, Some(Ending::Cancelled)));
        assert_eq!(console.problem, None);
    });
}

#[gpui::test]
fn closing_a_tab_cancels_its_run_and_ends_its_server_connection(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "wait", cx);
    open.run_all();
    open.wait_until_sent("wait");
    let tab = open.tab;
    open.cx.update(|window, _| window.remove_window());
    let Open { console, cx, .. } = open;
    TestAppContext::update(cx, |_| drop(console));
    wait_until(cx, |_| *world.database.closed_tabs.lock().unwrap() == [tab]);
    assert_eq!(*world.database.cancelled.lock().unwrap(), 1);
}

#[gpui::test]
fn an_error_is_underlined_until_the_text_changes(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1;\nfail nme", cx);
    open.cx.simulate_keystrokes("cmd-down cmd-enter");
    open.wait_for_end();
    let console = open.console.clone();
    let underlined = |cx: &mut VisualTestContext| {
        console.read_with(cx, |console, cx| {
            let diagnostics = console.editor.read(cx).diagnostics().unwrap();
            let mut ranges = diagnostics.iter().map(|it| it.range.clone());
            (ranges.next(), ranges.count())
        })
    };
    assert_eq!(underlined(open.cx), (Some(15..18), 0));
    open.cx.simulate_input("x");
    assert_eq!(underlined(open.cx), (None, 0));
}

#[gpui::test]
fn notices_have_a_page_that_opens_when_there_is_nothing_else(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "say hello", cx);
    let page = |open: &mut Open| {
        open.console
            .read_with(open.cx, |console, _| console.shown.as_ref().unwrap().page)
    };
    open.run_all();
    open.wait_for_end();
    assert_eq!(page(&mut open), Page::Notices);

    open.console.update_in(open.cx, |console, window, cx| {
        console.editor.update(cx, |editor, cx| {
            editor.set_value("select 1; say hi", window, cx)
        });
    });
    open.run_all();
    open.wait_for_end();
    assert_eq!(page(&mut open), Page::Statement(0));
}

#[gpui::test]
fn only_the_notices_on_screen_are_built(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, &"say hello;".repeat(300), cx);
    open.run_all();
    open.wait_for_end();
    open.cx.run_until_parked();
    let notices = open.console.read_with(open.cx, |console, _| {
        console.shown.as_ref().unwrap().notices.clone()
    });
    assert_eq!(
        notices.item_count(),
        201,
        "200 notices and how many more there are"
    );
    assert!(notices.bounds_for_item(0).is_some());
    assert!(notices.bounds_for_item(150).is_none());
    notices.scroll_to_end();
    open.console.update(open.cx, |_, cx| cx.notify());
    open.cx.run_until_parked();
    assert!(notices.bounds_for_item(200).is_some());
}

#[gpui::test]
fn an_export_reads_every_row_again_without_the_right_to_write(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("orders.csv");
    let mut open = open(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    let chosen = path.clone();
    open.console.update_in(open.cx, |console, window, cx| {
        console.export(&crate::grid::Csv, (window, cx));
    });
    open.cx.run_until_parked();
    open.cx.simulate_new_path_selection(move |_| Some(chosen));
    wait_until(open.cx, |_| path.exists());
    open.wait_for_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().lines().count(),
        5_001
    );
    let ran = world.database.ran.lock().unwrap().clone();
    assert_eq!(ran[1], ("select 1".to_owned(), true));
}

#[gpui::test]
fn a_tab_whose_connection_was_deleted_keeps_its_text(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1", cx);
    let saved = ConnectionStore::new(world.store.clone());
    world
        .block_on(saved.delete(world.connections[0].id))
        .unwrap();
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, cx| console.connection(cx).is_none())
    });
    open.console.update_in(open.cx, |console, window, cx| {
        console.run(Scope::Statement, (window, cx))
    });
    std::thread::sleep(Duration::from_millis(20));
    assert!(!open.is_working());
    assert_eq!(
        console.read_with(open.cx, |console, cx| console.text(cx).to_string()),
        "select 1"
    );
}
