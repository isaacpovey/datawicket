//! The labels the console asks about come from the real engine here.

use std::sync::Arc;

use datawicket_core::{engine::Engine, operation::Trait};
use datawicket_postgres::PostgresEngine;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{
    console::{question::Danger, runner::Prepare},
    test_world::{FakeDatabase, with_postgres::Server},
};

const ORDERS: &str = "create table orders (id int, status text);
    insert into orders values (1, 'paid'), (2, 'open')";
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

    /// It does not end by itself.
    fn send(&mut self, update: &str) {
        self.run(update);
        self.open.say_yes();
        let (runtime, server) = (self.runtime, self.server);
        let held_up = "select query from pg_stat_activity where application_name = 'DataWicket'
            and (wait_event = 'PgSleep' or wait_event_type = 'Lock')";
        wait_until(self.open.cx, |_| {
            runtime.block_on(server.texts(held_up)).len() == 1
        });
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
            cancel: CancellationToken::new(),
        };
        let answer = self.open.console.read_with(self.open.cx, |console, _| {
            console.link.as_ref().unwrap().runner.dangers(prepare)
        });
        let answer = self.runtime.block_on(answer).unwrap();
        answer.unwrap().unwrap().changes()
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
    starts_the_next_run_once_a_write_was_undone(&mut production);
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
    production.send(SLOW_UPDATE);
    assert_eq!(production.updates_sent(), 1);
    production.open.toggle_access();
    production.open.wait_for_end();
    assert!(!production.open.is_stopping_writes());
    let processes = production.server.processes();
    assert_eq!(production.runtime.block_on(processes).1, 0);
    assert_eq!(production.statuses(), ["sent", "open"]);
}

fn starts_the_next_run_once_a_write_was_undone(production: &mut Production) {
    let lock = "begin; select from orders for update";
    production.runtime.block_on(production.server.execute(lock));
    production.open.toggle_access();
    production.send("update orders set status = 'late' where id = 2");
    production.run("select status from orders where id = 2");
    production.open.wait_for_end();
    assert!(!production.open.has_problem());
    assert_eq!(production.open.cell_count(), 1);
    assert_eq!(production.statuses(), ["sent", "open"]);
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
