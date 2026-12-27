use std::{cell::RefCell, ops::Range, rc::Rc, sync::Arc};

use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};
use gpui::{App, Entity, Modifiers, point, px};

use super::*;
use crate::{
    complete::{Stale, sql::tests::shop},
    console::database::Place,
    palette::{KnownNames, SchemaChanged},
    playground::Layout,
    test_world::{connection, script_connection},
    tree::Tree,
};

fn world() -> World {
    World::of(vec![
        script_connection(Environment::Development),
        connection(Environment::Development),
    ])
}

impl Open<'_> {
    #[track_caller]
    fn run_script(&mut self, text: &'static str) {
        self.write(text);
        self.run_all();
        self.wait_for_end();
    }

    fn page(&mut self) -> Page {
        self.console
            .read_with(self.cx, |console, _| console.shown.as_ref().unwrap().page)
    }

    fn values(&mut self) -> Vec<(String, Option<u64>)> {
        self.console.read_with(self.cx, |console, _| {
            let script = console.shown.as_ref().unwrap().script.as_ref().unwrap();
            let values = script.named.iter();
            values.map(|it| (it.name.label.clone(), it.count)).collect()
        })
    }

    fn open_page(&mut self, page: Page) {
        self.console
            .update(self.cx, |console, cx| console.show_page(page, cx));
    }

    fn saved_database(&mut self) -> Option<String> {
        let console = self.console.clone();
        self.cx.update(|_, cx| console.content(cx).database)
    }

    pub(super) fn choose_database(&mut self, name: &str) {
        self.console.update(self.cx, |console, cx| {
            console.choose_database(name.to_owned(), cx);
        });
    }
}

#[gpui::test]
fn a_script_opens_on_the_last_documents_it_left(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    for (text, expected) in [
        (
            "leave carts 2; leave stale 3; leave total; print hi",
            Page::Value(1),
        ),
        ("leave since; leave total", Page::Value(1)),
        ("print hi", Page::Notices),
        ("find users", Page::Value(0)),
        ("leave carts 2; fail here", Page::Errors),
    ] {
        open.run_script(text);
        assert_eq!(open.page(), expected, "{text}");
    }
}

#[gpui::test]
fn every_value_has_a_tab_also_without_an_operation(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("leave total; leave stale 3; leave stale 2");
    let expected = [("total", None), ("stale", Some(3)), ("stale", Some(2))]
        .map(|(label, count)| (label.to_owned(), count));
    assert_eq!(open.values(), expected);
}

#[gpui::test]
fn another_run_opens_the_value_that_was_picked_wherever_it_is_now(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("leave total; leave stale 3; print hi");
    open.open_page(Page::Value(0));
    open.run_script("leave since; leave total; leave stale 3; print hi");
    assert_eq!(open.page(), Page::Value(1));
    open.open_page(Page::Notices);
    open.run_script("leave stale 3; print hi");
    assert_eq!(open.page(), Page::Notices);
    open.run_script("leave stale 3");
    assert_eq!(open.page(), Page::Value(0));
}

#[gpui::test]
fn an_error_in_a_script_has_a_page_and_underlines_its_line(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("find users;\n  fail nme;\nfind carts");
    assert_eq!(open.page(), Page::Errors);
    assert!(!open.has_problem(), "the page says it already");
    open.console.read_with(open.cx, |console, cx| {
        assert!(console.shown.as_ref().unwrap().failure.is_some());
        let diagnostics = console.editor.read(cx).diagnostics().unwrap();
        let ranges: Vec<_> = diagnostics.iter().map(|it| it.range.clone()).collect();
        assert_eq!(ranges, vec![Range { start: 14, end: 23 }]);
    });
}

#[gpui::test]
fn a_script_that_was_cancelled_leaves_no_operation_running(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "print hi; find users; wait", cx);
    open.run_all();
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, _| {
            let shown = console.shown.as_ref();
            shown.is_some_and(|shown| shown.page == Page::Notices)
        })
    });
    open.wait_until_sent("wait");
    open.cx.simulate_keystrokes("cmd-.");
    open.wait_for_end();
    assert_eq!(open.page(), Page::Notices);
    open.console.read_with(open.cx, |console, cx| {
        let shown = console.shown.as_ref().unwrap();
        assert!(matches!(shown.results.ending, Some(Ending::Cancelled)));
        let panel = shown.script.as_ref().unwrap().panel.read(cx);
        assert!(panel.has_ended());
    });
}

#[gpui::test]
fn a_run_starts_in_the_database_that_was_chosen(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "leave total", cx);
    open.choose_database("activity");
    assert_eq!(open.saved_database().as_deref(), Some("activity"));
    open.run_all();
    open.wait_for_end();
    open.switch_to(world.connections[1].id);
    assert_eq!(open.saved_database(), None, "it is on the other server");
    open.run_script("select 1");
    let asked = world.database.databases.lock().unwrap().clone();
    assert_eq!(asked, [Some("activity".to_owned()), None]);
}

#[gpui::test]
fn a_run_names_the_default_database_too(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("find users");
    let asked = world.database.databases.lock().unwrap().clone();
    assert_eq!(asked, [Some("test".to_owned())]);
}

#[gpui::test]
fn an_export_runs_the_script_again_where_it_ran_before(cx: &mut TestAppContext) {
    let world = world();
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("stale.csv");
    let mut open = open_writable(&world, "", cx);
    open.choose_database("activity");
    open.run_script("find users; leave stale 3; leave carts 2");
    open.open_page(Page::Value(0));
    open.choose_database("other");
    let chosen = path.clone();
    open.console.update_in(open.cx, |console, window, cx| {
        let [_, table] = console.exports().unwrap();
        console.export(table, (window, cx));
    });
    open.cx.run_until_parked();
    open.cx.simulate_new_path_selection(move |_| Some(chosen));
    wait_until(open.cx, |_| path.exists());
    open.wait_for_end();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "_id\n0\n1\n2\n");
    let users = "find users".to_owned();
    let ran = world.database.ran.lock().unwrap().clone();
    assert_eq!(ran, [(users.clone(), false), (users, true)]);
    let asked = world.database.databases.lock().unwrap().clone();
    assert_eq!(asked, vec![Some("activity".to_owned()); 2]);
}

#[gpui::test]
fn choosing_a_database_ends_a_run_that_was_meant_for_the_one_before(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Production)]);
    let mut open = open(&world, "", cx);
    open.toggle_access();
    open.choose_database("activity");

    open.write("drop slow");
    open.run_all();
    wait_until(open.cx, |_| world.database.is_preparing());
    open.choose_database("other");
    assert!(!open.is_working());
    assert!(open.has_problem());
    wait_until(open.cx, |_| !world.database.is_preparing());

    open.write("drop carts");
    open.run_all();
    open.wait_for_question();
    assert!(open.question().contains("other"));
    open.choose_database("activity");
    open.wait_until_question_is_gone();
    assert!(!open.is_working());

    open.toggle_access();
    open.write("wait");
    open.run_all();
    open.wait_until_sent("wait");
    open.choose_database("other");
    assert!(!open.is_working());

    open.run_script("find users");
    assert_eq!(open.ran(), ["wait", "find users"]);
    let asked = world.database.databases.lock().unwrap().clone();
    assert_eq!(
        asked,
        ["activity", "other"].map(|name| Some(name.to_owned()))
    );
}

/// It can have made a collection by then.
#[gpui::test]
fn names_are_fetched_again_when_a_script_is_left_for_another_database(cx: &mut TestAppContext) {
    let world = world();
    *world.database.names.lock().unwrap() = Some(shop::data());
    let mut open = open_writable(&world, "update orders; wait", cx);
    open.run_all();
    open.wait_until_sent("wait");
    let (console, id) = (open.console.clone(), world.connections[0].id);
    let names = console.read_with(open.cx, |console, _| console.services.names.clone());
    names.update(open.cx, |names, cx| names.load(cx));
    let known = |cx: &VisualTestContext| {
        console.read_with(cx, |console, cx| console.services.names.read(cx).of(id))
    };
    wait_until(open.cx, |cx| known(cx).is_some());
    let before = known(open.cx).unwrap();
    open.choose_database("activity");
    wait_until(open.cx, |cx| !Arc::ptr_eq(&known(cx).unwrap(), &before));
}

/// What it changed by then is there, and nobody hears how it ends.
#[gpui::test]
fn a_change_is_announced_when_its_script_is_left_behind(cx: &mut TestAppContext) {
    fn change_environment(open: &mut Open<'_>) {
        open.change_environment(Environment::Staging);
    }
    fn switch(open: &mut Open<'_>) {
        open.switch_to(open.world.connections[1].id);
    }
    fn close(open: &mut Open<'_>) {
        open.cx.update(|window, _| window.remove_window());
    }
    for leave in [change_environment, switch, close] {
        let world = world();
        let mut open = open_writable(&world, "update orders; wait", cx);
        let console = open.console.clone();
        open.run_all();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, _| console.stale == Stale::Everything)
        });
        let names = console.read_with(open.cx, |console, _| console.services.names.clone());
        let changed = Rc::<RefCell<Vec<_>>>::default();
        let seen = Rc::clone(&changed);
        open.cx.update(|_, cx| {
            let follow = move |_: Entity<KnownNames>, SchemaChanged(id): &_, _: &mut App| {
                seen.borrow_mut().push(*id)
            };
            cx.subscribe(&names, follow).detach();
        });
        leave(&mut open);
        let Open {
            console: last, cx, ..
        } = open;
        TestAppContext::update(cx, |_| drop((console, last)));
        TestAppContext::run_until_parked(cx);
        assert_eq!(*changed.borrow(), [world.connections[0].id]);
    }
}

#[gpui::test]
fn results_say_which_database_they_came_from_once_it_is_another(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("find carts");
    let mut earlier = |name: Option<&str>| {
        name.into_iter().for_each(|name| open.choose_database(name));
        open.console
            .read_with(open.cx, |console, cx| console.earlier_database(cx))
    };
    assert_eq!(earlier(None), None);
    assert_eq!(earlier(Some("activity")).as_deref(), Some("test"));
    assert_eq!(earlier(Some("test")), None);
}

#[gpui::test]
fn the_database_that_was_chosen_already_ends_nothing(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "wait", cx);
    open.run_all();
    open.wait_until_sent("wait");
    open.choose_database("test");
    assert!(open.is_working());
}

#[gpui::test]
fn only_the_value_on_screen_is_written_as_json(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("leave carts 2; leave stale 3");
    open.console.update(open.cx, |console, cx| {
        console.show_documents_as(Layout::Json, cx);
    });
    let console = open.console.clone();
    let written = |cx: &mut VisualTestContext| {
        console.read_with(cx, |console, cx| {
            let script = console.shown.as_ref().unwrap().script.as_ref().unwrap();
            let named = script.named.iter();
            named
                .map(|it| it.documents.read(cx).has_json())
                .collect::<Vec<_>>()
        })
    };
    wait_until(open.cx, |cx| written(cx) != [false, false]);
    assert_eq!(written(open.cx), [false, true]);
    open.open_page(Page::Value(0));
    wait_until(open.cx, |cx| written(cx) == [true, true]);
}

#[gpui::test]
fn a_run_ends_with_its_connection_while_it_is_being_prepared(cx: &mut TestAppContext) {
    let world = World::of(vec![script_connection(Environment::Production)]);
    let mut open = open(&world, "drop slow", cx);
    open.toggle_access();
    open.run_all();
    wait_until(open.cx, |_| world.database.is_preparing());
    open.change_environment(Environment::Development);
    assert!(!open.is_working());
    assert!(open.has_problem());
    wait_until(open.cx, |_| !world.database.is_preparing());
    assert_eq!(open.ran(), [""; 0]);
}

/// Printing and operations go through two channels, so either can be first.
#[gpui::test]
fn the_order_of_events_changes_nothing(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    for text in [
        "print hi; find users; leave carts 2",
        "find users; print hi; leave carts 2",
        "leave carts 2; print hi; find users",
        "leave carts 2; find users; print hi",
    ] {
        open.run_script(text);
        assert_eq!(open.page(), Page::Value(0), "{text}");
        assert_eq!(open.values(), [("carts".to_owned(), Some(2))], "{text}");
        open.console.read_with(open.cx, |console, cx| {
            let shown = console.shown.as_ref().unwrap();
            assert_eq!(shown.results.notices, ["hi"], "{text}");
            let panel = shown.script.as_ref().unwrap().panel.read(cx);
            assert!(!panel.is_empty(), "{text}");
        });
    }
}

#[gpui::test]
fn a_late_result_leaves_the_keyboard_in_the_operations(cx: &mut TestAppContext) {
    let world = world();
    let mut open = open(&world, "", cx);
    open.run_script("find users");
    world.database.is_slow.send_replace(true);
    open.write("find users; hold; leave carts 2");
    open.run_all();
    open.wait_until_sent("hold");
    open.cx.run_until_parked();
    let console = open.console.clone();
    let panel = console.read_with(open.cx, |console, _| {
        let script = console.shown.as_ref().unwrap().script.as_ref();
        script.unwrap().panel.clone()
    });
    open.cx
        .update(|window, cx| panel.focus_handle(cx).focus(window, cx));
    open.cx.simulate_keystrokes("down enter");
    world.database.is_slow.send_replace(false);
    open.wait_for_end();
    assert_eq!(open.values(), [("carts".to_owned(), Some(2))]);
    open.cx.simulate_keystrokes("down");
    open.cx.update(|window, cx| {
        let opened = panel.read(cx).shown_operation().unwrap();
        let tree = opened.returned.focus_handle(cx);
        assert!(tree.contains_focused(window, cx));
        assert!(Tree::details(&opened.returned, cx).is_some());
    });
}

#[gpui::test]
fn the_picker_offers_the_databases_that_the_server_has(cx: &mut TestAppContext) {
    let world = world();
    let database = |name: &str| CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Database,
            path: vec![name.to_owned()],
        },
        estimated_rows: None,
        size_bytes: None,
    };
    *world.database.catalog.lock().unwrap() = vec![database("activity"), database("shop")];
    let mut open = open(&world, "", cx);
    open.cx.run_until_parked();
    let console = open.console.clone();
    open.cx
        .simulate_click(point(px(160.), px(22.)), Modifiers::none());
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, _| {
            let places = &console.link.as_ref().unwrap().places;
            let known = places.get(&Place::Database);
            known.is_some_and(|known| known == &["activity", "shop"])
        })
    });
    open.cx.simulate_keystrokes("down down enter");
    assert_eq!(open.saved_database().as_deref(), Some("shop"));
}
