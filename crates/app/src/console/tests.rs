mod access;
mod aws;
mod fields;
mod left_behind;
mod on_mongo;
mod on_postgres;
mod run_again;
mod schema;
mod scripts;
mod suggestions;

use std::{sync::Arc, time::Duration};

use datawicket_core::connection::{Connection, ConnectionId, Environment};
use datawicket_store::Connections as ConnectionStore;
use gpui::{AppContext, Entity, EntityInputHandler, Focusable, TestAppContext, VisualTestContext};
use gpui_component::{Root, WindowExt};
use tokio_util::sync::CancellationToken;

use super::{Access, Console, Page, export::Subject, results::Ending, run::Scope, runner::Prepare};
use crate::{
    actions,
    shell::{SavedTab, TabKind, View},
    test_world::{World, press_and_release, wait_until},
};

struct Open<'a> {
    world: &'a World,
    console: Entity<Console>,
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
        cx,
    }
}

fn open_writable<'a>(world: &'a World, text: &str, cx: &'a mut TestAppContext) -> Open<'a> {
    let mut tab = open(world, text, cx);
    tab.toggle_access();
    assert_eq!(tab.access(), Some(Access::Writable));
    tab
}

impl Open<'_> {
    /// On the same connection.
    fn another_tab(&mut self, text: &str) -> Entity<Console> {
        let services = self
            .console
            .read_with(self.cx, |console, _| console.services.clone());
        let saved = SavedTab {
            connection: Some(self.world.connections[0].id),
            text: text.into(),
            ..SavedTab::new(TabKind::Console)
        };
        self.cx
            .update(|window, cx| cx.new(|cx| Console::new(&saved, services, (window, cx))))
    }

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

    fn shows_results(&mut self) -> bool {
        self.console
            .read_with(self.cx, |console, _| console.shown.is_some())
    }

    fn has_problem(&mut self) -> bool {
        self.console
            .read_with(self.cx, |console, _| console.problem.is_some())
    }

    /// The title of the one before a change.
    fn question(&mut self) -> String {
        self.console
            .read_with(self.cx, |console, cx| console.question(cx))
    }

    /// Cancel has the focus at first.
    #[track_caller]
    fn say_yes(&mut self) {
        self.wait_for_question();
        self.cx.simulate_keystrokes("tab");
        press_and_release(self.cx, "enter");
        self.wait_until_question_is_gone();
    }

    /// The editor gets the keyboard back once the question has faded out.
    #[track_caller]
    fn wait_until_question_is_gone(&mut self) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            cx.update(|window, cx| {
                let editor = console.focus_handle(cx);
                !window.has_active_dialog(cx) && editor.contains_focused(window, cx)
            })
        });
    }

    fn run_all(&mut self) {
        self.cx.simulate_keystrokes("shift-cmd-enter");
    }

    fn access(&mut self) -> Option<Access> {
        self.console
            .read_with(self.cx, |console, _| console.access())
    }

    fn is_stopping_writes(&mut self) -> bool {
        self.console
            .read_with(self.cx, |console, _| console.is_stopping_writes())
    }

    fn toggle_access(&mut self) {
        self.console
            .update(self.cx, |console, cx| console.toggle_access(cx));
    }

    fn switch_to(&mut self, connection: ConnectionId) {
        self.console
            .update(self.cx, |console, cx| console.switch_to(connection, cx));
    }

    /// The first one.
    #[track_caller]
    fn delete_connection(&mut self) {
        let saved = ConnectionStore::new(self.world.store.clone());
        let deleting = saved.delete(self.world.connections[0].id);
        self.world.block_on(deleting).unwrap();
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, cx| console.connection(cx).is_none())
        });
    }

    /// Of the first connection.
    #[track_caller]
    fn change_environment(&mut self, environment: Environment) {
        self.world.save(Connection {
            environment,
            ..self.world.connections[0].clone()
        });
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
fn text_that_gets_shorter_before_its_run_starts_does_not_run(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 123456", cx);
    open.console.update_in(open.cx, |console, window, cx| {
        console.run(Scope::Everything, (window, cx));
        let editor = console.editor.clone();
        editor.update(cx, |editor, cx| {
            let everything = 0.."select 123456".len();
            editor.replace_text_in_range(Some(everything), "x", window, cx);
        });
    });
    open.wait_for_end();
    assert!(open.has_problem());
    assert!(open.ran().is_empty());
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
        console.export((&crate::grid::Csv, Subject::EveryRow), (window, cx));
    });
    open.cx.run_until_parked();
    open.switch_to(world.connections[1].id);
    open.cx.simulate_new_path_selection(move |_| Some(path));
    open.wait_for_end();
    assert_eq!(open.ran(), ["select 1"]);
    assert!(open.has_problem());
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
    open.cx.update(|window, _| window.remove_window());
    let Open { console, cx, .. } = open;
    TestAppContext::update(cx, |_| drop(console));
    wait_until(cx, |_| {
        world.database.closed_tabs.lock().unwrap().len() == 1
    });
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
    let mut open = open(&world, "print hello 10100", cx);
    open.run_all();
    open.wait_for_end();
    open.cx.run_until_parked();
    let notices = open.console.read_with(open.cx, |console, _| {
        console.shown.as_ref().unwrap().notices.clone()
    });
    assert_eq!(
        notices.item_count(),
        10_001,
        "10,000 notices and how many more there are"
    );
    assert!(notices.bounds_for_item(0).is_some());
    assert!(notices.bounds_for_item(150).is_none());
    notices.scroll_to_end();
    open.console.update(open.cx, |_, cx| cx.notify());
    open.cx.run_until_parked();
    assert!(notices.bounds_for_item(10_000).is_some());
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
        console.export((&crate::grid::Csv, Subject::EveryRow), (window, cx));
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
fn closing_reads_only_the_start_of_a_blank_text(cx: &mut TestAppContext) {
    let world = World::new(&[]);
    for (text, is_lost) in [(" \n".to_owned(), false), ("\n".repeat(20_000), true)] {
        let open = open(&world, &text, cx);
        open.cx.update(|_, cx| {
            assert_eq!(open.console.lost_on_close(cx).is_some(), is_lost);
        });
    }
}

#[gpui::test]
fn a_tab_whose_connection_was_deleted_keeps_its_text(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1", cx);
    open.delete_connection();
    let console = open.console.clone();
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
