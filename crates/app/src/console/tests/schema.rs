use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};
use datawicket_runtime::ConnectionState;
use gpui::{Modifiers, point, px};

use super::*;
use crate::{
    complete::{Known, sql::tests::shop},
    console::{database::Place, problem::Problem},
    test_world::{connection, script_connection},
};

fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

impl Open<'_> {
    pub(super) fn choose_schema(&mut self, name: Option<&str>) {
        let name = name.map(str::to_owned);
        self.console.update(self.cx, |console, cx| {
            console.choose((Place::Schema, name), cx);
        });
    }

    fn saved_schema(&mut self) -> Option<String> {
        let console = self.console.clone();
        self.cx.update(|_, cx| console.content(cx).schema)
    }

    fn asked_in(&self) -> Vec<Option<String>> {
        self.world.database.schemas.lock().unwrap().clone()
    }

    fn earlier_schema(&mut self) -> Option<String> {
        self.console
            .read_with(self.cx, |console, cx| console.earlier_schema(cx))
    }

    fn is_connected(&self) -> bool {
        self.console.read_with(self.cx, |console, _| {
            let state = console.link.as_ref().unwrap().state.borrow();
            matches!(*state, ConnectionState::Open)
        })
    }

    /// As the editor writes it.
    fn table_names(&mut self) -> Vec<String> {
        self.console.read_with(self.cx, |console, cx| {
            match &console.link.as_ref().unwrap().names.read(cx).known {
                Known::Sql(catalog) => {
                    let tables = catalog.tables.iter();
                    tables.map(|table| table.names.join(".")).collect()
                }
                Known::Script { .. } => vec![],
            }
        })
    }

    #[track_caller]
    fn wait_for_table_named(&mut self, name: &str) {
        for _ in 0..1_000 {
            self.cx.run_until_parked();
            if self.table_names().iter().any(|it| it == name) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no {name}");
    }
}

#[gpui::test]
fn the_question_and_the_run_are_about_the_same_schema(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "update orders", cx);
    open.toggle_access();
    for schema in [None, Some("sales"), None] {
        open.choose_schema(schema);
        world.database.schemas.lock().unwrap().clear();
        open.run_all();
        open.say_yes();
        open.wait_for_end();
        assert_eq!(open.asked_in(), vec![schema.map(str::to_owned); 2]);
    }
}

#[gpui::test]
fn a_run_does_not_leave_the_connection_that_the_question_was_about(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "update orders", cx);
    open.toggle_access();
    for is_lost in [true, false] {
        open.run_all();
        open.wait_for_question();
        if is_lost {
            world.database.reconnect();
        }
        open.say_yes();
        open.wait_for_end();
        assert_eq!(open.has_problem(), is_lost);
        assert_eq!(open.ran().is_empty(), is_lost);
        assert!(open.is_connected(), "other tabs are on it too");
    }
}

#[gpui::test]
fn choosing_a_schema_ends_a_run_that_was_meant_for_the_one_before(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let mut open = open(&world, "update orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_question();
    open.choose_schema(None);
    assert!(open.is_working(), "it was chosen already");
    open.choose_schema(Some("sales"));
    open.wait_until_question_is_gone();
    assert!(!open.is_working());
    assert!(open.has_problem());
    assert_eq!(open.ran(), [""; 0]);
}

#[gpui::test]
fn choosing_a_schema_reads_the_names_again_if_a_run_may_have_changed_them(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    *world.database.names.lock().unwrap() = Some(shop::data());
    let mut open = open_writable(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    open.wait_for_table_named("billing.orders");
    let asked = *world.database.names_asked.lock().unwrap();
    open.write("linger");
    open.run_all();
    open.wait_until_sent("linger");
    open.choose_schema(Some("billing"));
    wait_until(open.cx, |_| {
        *world.database.names_asked.lock().unwrap() > asked
    });
}

#[gpui::test]
fn rows_of_a_lost_connection_are_not_exported(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let folder = tempfile::TempDir::new().unwrap();
    let mut open = open(&world, "", cx);
    for (text, is_lost) in [
        ("select 1", false),
        ("select 1", true),
        ("select 1; fail", true),
    ] {
        let path = folder.path().join("orders.csv");
        open.write(text);
        open.run_all();
        open.wait_for_end();
        open.console.update(open.cx, |console, cx| {
            console.show_page(Page::Statement(0), cx);
        });
        let ran = open.ran().len();
        if is_lost {
            world.database.reconnect();
        }
        assert!(open.export());
        let chosen = path.clone();
        open.cx.simulate_new_path_selection(move |_| Some(chosen));
        let console = open.console.clone();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, _| {
                console.exported.is_some() || console.problem.is_some()
            })
        });
        assert_eq!(open.ran().len() == ran, is_lost, "{text}");
        assert_eq!(path.exists(), !is_lost, "{text}");
        let expected = is_lost.then(Problem::rows_left_behind);
        assert_eq!(open.problem(), expected, "{text}");
        assert!(open.is_connected(), "other tabs are on it too");
        if !is_lost {
            std::fs::remove_file(path).unwrap();
        }
    }
}

#[gpui::test]
fn an_export_looks_where_the_results_came_from(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("orders.csv");
    let mut open = open(&world, "select 1", cx);
    open.choose_schema(Some("sales"));
    open.run_all();
    open.wait_for_end();
    assert_eq!(open.earlier_schema(), None);
    open.choose_schema(Some("archive"));
    assert!(open.earlier_schema().unwrap().contains("sales"));
    let chosen = path.clone();
    assert!(open.export());
    open.cx.simulate_new_path_selection(move |_| Some(chosen));
    wait_until(open.cx, |_| path.exists());
    open.wait_for_end();
    assert_eq!(open.asked_in(), vec![some("sales"); 2]);
}

#[gpui::test]
fn results_of_the_default_schema_say_so_once_another_is_chosen(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    open.choose_schema(Some("sales"));
    assert!(open.earlier_schema().is_some());
    open.choose_schema(None);
    assert_eq!(open.earlier_schema(), None);
}

#[gpui::test]
fn another_connection_starts_without_a_schema(cx: &mut TestAppContext) {
    let world = World::of(vec![
        connection(Environment::Development),
        connection(Environment::Development),
        script_connection(Environment::Development),
    ]);
    let mut open = open(&world, "", cx);
    open.choose_schema(Some("sales"));
    assert_eq!(open.saved_schema(), some("sales"));
    open.switch_to(world.connections[1].id);
    assert_eq!(open.saved_schema(), None);
    open.switch_to(world.connections[2].id);
    open.console.update(open.cx, |console, cx| {
        assert!(console.schema_picker(cx).is_none(), "it has no schemas");
    });
}

#[gpui::test]
fn tables_of_the_chosen_schema_are_suggested_by_name_alone(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    *world.database.names.lock().unwrap() = Some(shop::data());
    let mut open = open(&world, "select 1", cx);
    open.run_all();
    open.wait_for_end();
    open.wait_for_table_named("billing.orders");
    let asked = *world.database.names_asked.lock().unwrap();
    open.choose_schema(Some("billing"));
    open.wait_for_table_named("public.orders");
    assert!(open.table_names().contains(&"orders".to_owned()));
    open.choose_schema(None);
    open.wait_for_table_named("billing.orders");
    open.run_all();
    open.wait_for_end();
    let asked_again = *world.database.names_asked.lock().unwrap() - asked;
    assert_eq!(asked_again, 0, "they are the same names");
}

#[gpui::test]
fn the_picker_offers_the_schemas_and_the_way_back(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let schema = |name: &str| CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Schema,
            path: vec!["shop".to_owned(), name.to_owned()],
        },
        estimated_rows: None,
        size_bytes: None,
    };
    *world.database.catalog.lock().unwrap() = vec![schema("public"), schema("sales")];
    let mut open = open(&world, "", cx);
    open.cx.run_until_parked();
    for (keys, expected) in [
        ("down down down enter", some("sales")),
        ("down enter", None),
    ] {
        open.cx
            .simulate_click(point(px(160.), px(22.)), Modifiers::none());
        let console = open.console.clone();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, _| {
                let places = &console.link.as_ref().unwrap().places;
                let known = places.get(&Place::Schema);
                known.is_some_and(|known| known == &["public", "sales"])
            })
        });
        open.cx.simulate_keystrokes(keys);
        assert_eq!(open.saved_schema(), expected);
    }
}
