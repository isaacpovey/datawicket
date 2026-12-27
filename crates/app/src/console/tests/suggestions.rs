//! What the editor suggests, from the keys to the text.

mod late;

use std::sync::{Arc, Mutex};

use datawicket_core::catalog::ObjectRef;
use datawicket_postgres::PostgresEngine;
use gpui::{App, Modifiers, Pixels, Point, point, px};
use tokio::runtime::Runtime;

use super::*;
use crate::palette::{OpenFound, Target};
use crate::{
    complete::{Known, sql::tests::shop, typing::Reason},
    test_world::{FakeDatabase, connection, script_connection, with_postgres::Server},
};

fn with_shop(environment: Environment) -> World {
    let world = World::new(&[environment]);
    *world.database.names.lock().unwrap() = Some(shop::data());
    world
}

impl Open<'_> {
    pub(super) fn write(&mut self, text: &str) {
        self.console.update_in(self.cx, |console, window, cx| {
            console.editor.update(cx, |editor, cx| {
                editor.set_value(text.to_owned(), window, cx);
                editor.set_selected_range(text.len()..text.len(), cx);
            });
        });
        self.cx.run_until_parked();
    }

    pub(super) fn text(&mut self) -> String {
        self.console
            .read_with(self.cx, |console, cx| console.text(cx).to_string())
    }

    /// The labels, when the list is for the text as it is.
    pub(super) fn suggested(&mut self) -> Option<Vec<String>> {
        self.console.read_with(self.cx, |console, cx| {
            let completion = console.completion.read(cx);
            let list = completion.list().filter(|_| completion.takes_keys())?;
            Some(list.found.iter().map(|it| it.label.clone()).collect())
        })
    }

    #[track_caller]
    pub(super) fn type_and_wait(&mut self, typed: &str) -> Vec<String> {
        self.cx.simulate_input(typed);
        self.wait_for_list()
    }

    #[track_caller]
    pub(super) fn wait_for_list(&mut self) -> Vec<String> {
        for _ in 0..1_000 {
            self.cx.run_until_parked();
            if let Some(found) = self.suggested() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no list");
    }

    /// Nothing opens a connection before the first run.
    #[track_caller]
    fn connect(&mut self) {
        self.write("select 1");
        self.run_all();
        self.wait_for_end();
        self.wait_for_table("orders");
    }

    #[track_caller]
    fn wait_for_table(&mut self, name: &str) {
        let console = self.console.clone();
        wait_until(self.cx, |cx| {
            console.read_with(cx, |console, cx| knows_table(console, name, cx))
        });
    }

    fn position_of(&mut self, offset: usize) -> Point<Pixels> {
        self.cx.run_until_parked();
        self.console.read_with(self.cx, |console, cx| {
            let editor = console.editor.read(cx);
            let bounds = editor.range_to_bounds(&(offset..offset)).unwrap();
            bounds.origin + point(px(2.), px(8.))
        })
    }
}

/// In any schema.
fn knows_table(console: &Console, name: &str, cx: &App) -> bool {
    let names = console.link.as_ref().unwrap().names.read(cx);
    let Known::Sql(catalog) = &names.known else {
        return false;
    };
    catalog.tables.iter().any(|table| table.name() == name)
}

#[gpui::test]
fn what_is_suggested_depends_on_the_language(cx: &mut TestAppContext) {
    let sql = connection(Environment::Development);
    let scripts = script_connection(Environment::Development);
    let (sql_id, scripts_id) = (sql.id, scripts.id);
    let world = World::of(vec![sql, scripts]);
    let mut open = open(&world, "", cx);
    for (id, text, first) in [
        (sql_id, "sel", "select"),
        (scripts_id, "db.runC", "runCommand"),
        (sql_id, "sel", "select"),
    ] {
        open.console
            .update(open.cx, |console, cx| console.switch_to(id, cx));
        open.write(text);
        open.cx.simulate_keystrokes("ctrl-space");
        assert_eq!(open.wait_for_list()[0], first);
    }
}

#[gpui::test]
fn typing_opens_a_list_and_enter_or_tab_takes_from_it(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    for accept in ["enter", "tab"] {
        open.write("select * from orders o where ");
        assert_eq!(open.suggested(), None);
        let found = open.type_and_wait("o.st");
        assert_eq!(found[..2], ["status", "store_id"]);
        open.cx.simulate_keystrokes("down");
        open.cx.simulate_keystrokes(accept);
        assert_eq!(open.text(), "select * from orders o where o.store_id");
        open.cx.run_until_parked();
        assert_eq!(open.suggested(), None);
    }

    open.cx.simulate_keystrokes("enter");
    assert!(open.text().ends_with('\n'));
}

#[gpui::test]
fn escape_and_moving_away_close_the_list(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    for key in ["escape", "left", "cmd-left"] {
        open.write("select * from ");
        open.type_and_wait("or");
        open.cx.simulate_keystrokes(key);
        assert_eq!(open.suggested(), None, "{key}");
        assert_eq!(open.text(), "select * from or", "{key}");
    }
    open.write("select ");
    assert_eq!(open.suggested(), None);
    open.cx.simulate_keystrokes("ctrl-space");
    assert!(!open.wait_for_list().is_empty());
}

#[gpui::test]
fn what_was_found_for_older_text_is_never_offered(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    open.write("select * from ");
    assert_eq!(open.type_and_wait("or")[0], "orders");
    // The first letter's results have not come back when the second is typed.
    let completion = open
        .console
        .read_with(open.cx, |console, _| console.completion.clone());
    open.console.update_in(open.cx, |console, window, cx| {
        for typed in ["select * from s", "select * from cu"] {
            console.editor.update(cx, |editor, cx| {
                editor.set_value(typed, window, cx);
                editor.set_selected_range(typed.len()..typed.len(), cx);
            });
            completion.update(cx, |completion, cx| {
                completion.ask(Reason::Asked, cx);
                assert!(!completion.takes_keys());
            });
        }
    });
    assert_eq!(open.wait_for_list()[0], "customers");
}

#[gpui::test]
fn a_schema_change_in_the_app_changes_the_suggestions(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open_writable(&world, "", cx);
    open.connect();
    for (source, name) in [
        ("drop everything else", "gift_cards"),
        // A function can do more than its call says.
        ("call add_table()", "gift_carriers"),
    ] {
        let is_suggested = |open: &mut Open<'_>| {
            open.write("select * from ");
            open.type_and_wait("ca").contains(&name.to_owned())
        };
        assert!(!is_suggested(&mut open));

        let mut added = shop::data().objects.remove(1);
        added.object = shop::table(&format!("public.{name}"));
        let mut names = shop::data();
        names.objects.insert(0, added);
        *world.database.names.lock().unwrap() = Some(names);
        open.write(source);
        open.run_all();
        open.wait_for_end();
        open.wait_for_table(name);
        assert!(is_suggested(&mut open));
    }
}

#[gpui::test]
fn names_from_earlier_runs_go_first(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    open.write("select settled_at from orders");
    open.run_all();
    open.wait_for_end();
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.update_in(cx, |console, window, cx| {
            console.editor.update(cx, |editor, cx| {
                editor.set_value("select s from orders", window, cx);
                editor.set_selected_range(8..8, cx);
            });
            let completion = console.completion.clone();
            completion.update(cx, |completion, cx| {
                completion.ask(Reason::Asked, cx);
            });
        });
        cx.run_until_parked();
        let first = console.read_with(cx, |console, cx| {
            let list = console.completion.read(cx).list()?;
            Some(list.found[0].label.clone())
        });
        first.as_deref() == Some("settled_at")
    });
}

#[gpui::test]
fn the_card_asks_the_server_for_indexes_once(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    *world.database.details.lock().unwrap() = vec![shop::orders_detail()];
    let mut open = open(&world, "", cx);
    open.connect();
    for _ in 0..2 {
        open.write("select * from orders where ");
        open.type_and_wait("st");
        let console = open.console.clone();
        wait_until(open.cx, |cx| {
            console.read_with(cx, |console, cx| {
                let completion = console.completion.read(cx);
                let subject = completion.list().unwrap().found[0].subject.clone();
                let card = completion.card(&subject.unwrap(), cx).unwrap();
                card.parts[0].code == "orders_status_placed_idx"
            })
        });
    }
    let described = world.database.described.lock().unwrap().clone();
    assert_eq!(described, [shop::table("public.orders")]);
}

type OpenedTables = Arc<Mutex<Vec<(ConnectionId, ObjectRef)>>>;

fn opened_tables(open: &mut Open<'_>) -> (OpenedTables, gpui::Subscription) {
    let opened = OpenedTables::default();
    let subscription = open.cx.update(|_, cx| {
        let opened = Arc::clone(&opened);
        cx.subscribe(&open.console, move |_, found: &OpenFound, _| {
            if let Target::Object(connection, table) = &found.target {
                opened.lock().unwrap().push((*connection, table.clone()));
            }
        })
    });
    (opened, subscription)
}

#[gpui::test]
fn a_click_with_the_command_key_opens_the_table(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    let (opened, _subscription) = opened_tables(&mut open);
    open.write("select status from orders");
    let ran = open.ran().len();
    let status = open.position_of("select st".len());
    open.cx.simulate_click(status, Modifiers::command());
    wait_until(open.cx, |_| !opened.lock().unwrap().is_empty());
    assert_eq!(
        *opened.lock().unwrap(),
        [(world.connections[0].id, shop::table("public.orders"))]
    );
    assert_eq!(open.ran().len(), ran);
}

#[gpui::test]
fn resting_on_a_name_shows_its_card(cx: &mut TestAppContext) {
    let world = with_shop(Environment::Development);
    let mut open = open(&world, "", cx);
    open.connect();
    open.write("select status from orders");
    let name = |open: &mut Open<'_>| {
        open.console.read_with(open.cx, |console, cx| {
            let completion = console.completion.read(cx);
            Some(completion.pointed()?.range.clone())
        })
    };
    let status = open.position_of("select st".len());
    open.cx.simulate_mouse_move(status, None, Modifiers::none());
    assert_eq!(name(&mut open), None);
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, cx| {
            console.completion.read(cx).pointed().is_some()
        })
    });
    assert_eq!(name(&mut open), Some(7..13));

    let nowhere = open.position_of("select status f".len());
    open.cx
        .simulate_mouse_move(nowhere, None, Modifiers::none());
    assert_eq!(name(&mut open), None);
}

const GIFT_CARDS: &str = r#"
    create schema "Till 2";
    create type mood as enum ('fine', 'it''s "odd"\');
    create table "Till 2"."Gift Cards" ("Order" int primary key, "How it is" mood not null);
    create table "Till 2".notes (gift_card int references "Till 2"."Gift Cards", note text);
"#;

/// What is typed, and the text with the first suggestion.
const TAKEN: &[(&str, &str)] = &[
    ("select * from gift", r#""Till 2"."Gift Cards""#),
    (" g join notes", r#""Till 2".notes"#),
    (" n on ", r#"n.gift_card = g."Order""#),
    (" where g.how", r#"g."How it is""#),
    (" = odd", r#"E'it''s "odd"\\'"#),
];

fn suggestions_follow_the_server(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    let world = World::with_engine(
        vec![server.connection()],
        (
            Arc::new(FakeDatabase::default()),
            Arc::new(PostgresEngine::default()),
        ),
    );
    let mut open = open_writable(&world, "", cx);
    open.write(GIFT_CARDS);
    open.run_all();
    open.wait_for_end();
    assert!(!open.has_problem());
    open.wait_for_table("Gift Cards");

    open.write("");
    for (typed, taken) in TAKEN {
        open.type_and_wait(typed);
        open.cx.simulate_keystrokes("enter");
        assert!(open.text().ends_with(taken), "{} {taken}", open.text());
    }
    open.run_all();
    open.wait_for_end();
    assert!(!open.has_problem(), "{}", open.text());

    open.write(r#"drop table "Till 2".notes"#);
    open.run_all();
    open.wait_for_end();
    let console = open.console.clone();
    wait_until(open.cx, |cx| {
        console.read_with(cx, |console, cx| !knows_table(console, "notes", cx))
    });
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn suggestions_follow_the_server_on_postgres_14(cx: &mut TestAppContext) {
    suggestions_follow_the_server("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn suggestions_follow_the_server_on_postgres_18(cx: &mut TestAppContext) {
    suggestions_follow_the_server("18", cx);
}
