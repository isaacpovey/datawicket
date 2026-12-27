//! The labels the console asks about come from the real engine here.

use std::path::Path;

use datawicket_core::{engine::Engine, operation::Trait};
use datawicket_postgres::PostgresEngine;
use tokio::runtime::Runtime;

use super::*;
use crate::{
    console::question::Danger,
    test_world::{FakeDatabase, with_postgres::Server},
};

const ORDERS: &str = "create table orders (id int, status text);
    insert into orders values (1, 'paid'), (2, 'open')";
const TIDY: &str = "create schema harmless; create schema sales;
    create function harmless.tidy() returns int language sql stable as 'select 1';
    create function sales.tidy() returns int language sql volatile
        as $$ update public.orders set status = 'tidy'; select 1 $$";
const ARCHIVE: &str = "create schema archive;
    create table sales.orders (note text); insert into sales.orders values ('from sales');
    create table archive.orders (note text);
    insert into archive.orders values ('from the archive')";
const UPDATE: &str = "update orders set status = 'sent' where id = 1";
const SLOW_UPDATE: &str =
    "update orders set status = 'late' where id = 2 and pg_sleep(600) is not null";

/// One tab on a production server.
struct Production<'a> {
    runtime: &'a Runtime,
    server: &'a Server,
    open: Open<'a>,
}

impl Production<'_> {
    fn write(&mut self, text: &str) {
        self.open
            .console
            .update_in(self.open.cx, |console, window, cx| {
                console
                    .editor
                    .update(cx, |editor, cx| editor.set_value(text, window, cx));
            });
    }

    fn run(&mut self, text: &str) {
        self.write(text);
        self.open.run_all();
    }

    fn show_second_result(&mut self) {
        self.open.console.update(self.open.cx, |console, cx| {
            console.show_page(Page::Statement(1), cx);
        });
    }

    /// On every connection of the app, as when a tunnel breaks.
    fn hang_up(&self) {
        let hang_up = "select pg_terminate_backend(pid) from pg_stat_activity
            where application_name = 'DataWicket'";
        self.runtime.block_on(self.server.execute(hang_up));
    }

    fn statuses(&self) -> Vec<String> {
        let select = "select status from orders order by id";
        self.runtime.block_on(self.server.texts(select))
    }

    /// What the server heard from the app that would change the table.
    fn updates_sent(&self) -> usize {
        let heard = "select query from pg_stat_activity
            where application_name = 'DataWicket' and query ~* '(update|delete)'";
        self.runtime.block_on(self.server.texts(heard)).len()
    }

    fn dangers(&mut self, text: &str) -> Vec<Danger> {
        let prepare = Prepare {
            source: Arc::new(text.to_owned()),
            schema: None,
            cancel: CancellationToken::new(),
        };
        let answer = self.open.console.read_with(self.open.cx, |console, _| {
            console.link.as_ref().unwrap().runner.prepare(prepare)
        });
        let answer = self.runtime.block_on(answer).unwrap();
        answer.unwrap().dangers.unwrap().changes()
    }
}

fn changes_on_production_need_a_yes(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    runtime.block_on(server.execute(ORDERS));
    let connection = Connection {
        environment: Environment::Production,
        ..server.connection()
    };
    let engine: Arc<dyn Engine> = Arc::new(PostgresEngine::default());
    let world = World::with_engine(
        vec![connection],
        (Arc::new(FakeDatabase::default()), engine),
    );
    let mut production = Production {
        runtime: &runtime,
        server: &server,
        open: open(&world, "", cx),
    };
    names_why_a_statement_is_dangerous(&mut production);
    asks_before_a_change(&mut production);
    stops_a_write_that_was_sent(&mut production);
    asks_about_what_the_chosen_schema_makes_of_it(&mut production);
    exports_the_table_that_the_run_read(&mut production);
    stays_on_the_connection_it_was_on(&mut production);
}

/// The second statement only finds this table after the first.
fn exports_the_table_that_the_run_read(production: &mut Production) {
    let server = production.server;
    production.runtime.block_on(server.execute(ARCHIVE));
    let folder = tempfile::TempDir::new().unwrap();
    let path = folder.path().join("orders.csv");
    production.open.choose_schema(Some("sales"));
    production.run("set search_path to archive; select * from orders");
    production.open.say_yes();
    production.open.wait_for_end();
    production.show_second_result();
    assert_eq!(production.open.cell_count(), 1);
    assert!(production.open.export());
    let chosen = path.clone();
    production
        .open
        .cx
        .simulate_new_path_selection(move |_| Some(chosen));
    production.open.wait_for_end();
    assert!(!production.open.has_problem());
    let written = std::fs::read_to_string(path).unwrap();
    assert!(written.contains("from the archive"));
}

/// A new one has the default path again, where `orders` is the table in `public`.
fn stays_on_the_connection_it_was_on(production: &mut Production) {
    let folder = tempfile::TempDir::new().unwrap();
    production.open.choose_schema(None);
    let before = production.statuses();
    for asks in [true, false] {
        production.run("set search_path to archive; select * from orders");
        production.open.say_yes();
        production.open.wait_for_end();
        assert!(!production.open.has_problem());
        if asks {
            production.run("delete from orders");
            production.open.wait_for_question();
            production.hang_up();
            production.open.say_yes();
        } else {
            production.show_second_result();
            production.hang_up();
            assert!(production.open.export());
            let path = folder.path().join("orders.csv");
            let chosen = move |_: &Path| Some(path);
            production.open.cx.simulate_new_path_selection(chosen);
            production.open.cx.run_until_parked();
        }
        production.open.wait_for_end();
        assert!(production.open.has_problem());
        assert_eq!(production.statuses(), before);
    }
}

/// The same text only reads in one schema and changes data in the other.
fn asks_about_what_the_chosen_schema_makes_of_it(production: &mut Production) {
    let server = production.server;
    production.runtime.block_on(server.execute(TIDY));
    if production.open.access() == Some(Access::ReadOnly) {
        production.open.toggle_access();
    }
    for schema in [Some("harmless"), Some("sales"), Some("harmless")] {
        production.open.choose_schema(schema);
        production.run("select tidy()");
        if schema == Some("sales") {
            production.open.wait_for_question();
            production.open.cx.simulate_keystrokes("escape");
            production.open.wait_until_question_is_gone();
            assert_eq!(production.statuses(), ["sent", "open"]);
            production.open.run_all();
            production.open.say_yes();
        }
        production.open.wait_for_end();
        assert!(!production.open.has_problem());
        assert_eq!(production.open.cell_count(), 1);
        let is_changed = production.statuses() == ["tidy", "tidy"];
        assert_eq!(is_changed, schema == Some("sales"));
        let undo = "update orders set status = 'sent' where id = 1;
            update orders set status = 'open' where id = 2";
        production.runtime.block_on(server.execute(undo));
    }
}

fn asks_before_a_change(production: &mut Production) {
    production.run(UPDATE);
    production.open.wait_for_end();
    assert!(production.open.has_problem(), "the tab is read only");
    assert_eq!(production.updates_sent(), 0);

    production.open.toggle_access();
    production.run("select * from orders");
    production.open.wait_for_end();
    assert_eq!(production.open.cell_count(), 2, "a read needs no answer");

    production.run(UPDATE);
    production.open.wait_for_question();
    production.open.cx.simulate_keystrokes("escape");
    production.open.wait_for_end();
    production.open.wait_until_question_is_gone();
    assert_eq!(production.updates_sent(), 0);
    assert_eq!(production.statuses(), ["paid", "open"]);

    production.run(UPDATE);
    production.open.say_yes();
    production.open.wait_for_end();
    assert_eq!(production.statuses(), ["sent", "open"]);
}

fn names_why_a_statement_is_dangerous(production: &mut Production) {
    let update = production.dangers(UPDATE);
    let delete = production.dangers("delete from orders");
    let drop = production.dangers("drop table orders");
    assert_eq!(update, [Danger::new("update orders", &[])]);
    assert_eq!(
        delete,
        [Danger::new("delete from orders", &[Trait::NoFilter])]
    );
    assert_eq!(
        drop,
        [Danger::new("drop table orders", &[Trait::ChangesSchema])]
    );
}

fn stops_a_write_that_was_sent(production: &mut Production) {
    production.run(SLOW_UPDATE);
    production.open.say_yes();
    let (runtime, server) = (production.runtime, production.server);
    wait_until(production.open.cx, |_| {
        runtime.block_on(server.processes()).1 == 1
    });
    assert_eq!(production.updates_sent(), 1);
    production.open.toggle_access();
    production.open.wait_for_end();
    assert!(!production.open.is_stopping_writes());
    assert_eq!(production.runtime.block_on(server.processes()).1, 0);
    assert_eq!(production.statuses(), ["sent", "open"]);
}

/// Both tabs share a session, which ends when one of them loses its connection.
fn a_commit_does_not_seem_to_work_after_the_rollback(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    runtime.block_on(server.execute(ORDERS));
    let engine: Arc<dyn Engine> = Arc::new(PostgresEngine::default());
    let world = World::with_engine(
        vec![server.connection()],
        (Arc::new(FakeDatabase::default()), engine),
    );
    let mut open = open_writable(&world, "begin; delete from orders", cx);
    let mut other = open.another_tab("select pg_terminate_backend(pg_backend_pid())");
    let run = |open: &mut Open| {
        open.console.update_in(open.cx, |console, window, cx| {
            console.run(Scope::Everything, (window, cx));
        });
        open.wait_for_end();
        open.has_problem()
    };
    assert!(!run(&mut open));
    std::mem::swap(&mut open.console, &mut other);
    open.toggle_access();
    assert!(run(&mut open), "its own connection was lost");
    open.write("select 1");
    assert!(!run(&mut open), "the loss was on screen");
    std::mem::swap(&mut open.console, &mut other);
    open.write("commit");
    assert!(run(&mut open), "there is nothing left to commit");
    assert!(!run(&mut open), "it was told");
    let ids = runtime.block_on(server.texts("select id::text from orders order by id"));
    assert_eq!(ids, ["1", "2"]);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn a_commit_does_not_seem_to_work_after_the_rollback_on_postgres_14(cx: &mut TestAppContext) {
    a_commit_does_not_seem_to_work_after_the_rollback("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn a_commit_does_not_seem_to_work_after_the_rollback_on_postgres_18(cx: &mut TestAppContext) {
    a_commit_does_not_seem_to_work_after_the_rollback("18", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn changes_on_production_need_a_yes_on_postgres_14(cx: &mut TestAppContext) {
    changes_on_production_need_a_yes("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn changes_on_production_need_a_yes_on_postgres_18(cx: &mut TestAppContext) {
    changes_on_production_need_a_yes("18", cx);
}
