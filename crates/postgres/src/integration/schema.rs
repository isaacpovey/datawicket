//! Tabs that chose a schema. `which()` answers where it was found, and is harmless only in
//! `public`.

use std::{sync::Arc, time::Duration};

use datawicket_core::{
    engine::{EngineError, Place, PrepareRequest, Prepared, RunRequest},
    operation::Risk::{self, Change, High, Read},
    value::Value,
};
use tokio::time::{sleep, timeout};

use super::{
    console::{Admits, Console, FixedPassword, Outcome, plain},
    on_each_version,
    relay::{Relay, Silent},
    server::{Server, USER},
    waiting::{NEVER_ENDS_UNREAD, soon},
};

on_each_version!(
    each_schema_has_its_own_labels,
    a_tab_stays_as_postgres_leaves_it,
    names_that_need_care,
    schemas_that_cannot_be_used,
    another_schema_starts_afresh,
    a_question_sees_what_earlier_runs_did,
    a_question_leaves_the_transaction_as_it_was,
    a_question_that_is_stopped_harms_nothing,
    a_question_waits_for_its_turn,
    a_transaction_that_a_question_lost_is_reported,
    a_run_stays_on_the_connection_it_expects,
    a_question_does_not_look_past_the_end_of_a_transaction,
    a_question_does_not_trust_names_that_the_source_moves,
    without_a_schema_nothing_is_added,
    a_run_that_was_stopped_or_lost,
);

const WHICH: &str = "select which()";
const CONNECTION: &str = "select pg_backend_pid()";
const TRANSACTION_ID: &str = "select txid_current()::text";

const SETUP: &str = "
    create schema sales; create schema own;
    create function public.which() returns text language sql stable as $$ select 'public' $$;
    create function sales.which() returns text language plpgsql volatile
        as $$ begin return 'sales'; end $$;
    create function own.which() returns text language plpgsql volatile
        as $$ begin return 'own'; end $$;
    create table public.fired (at text); create table public.parent (id int);
    create function public.note() returns trigger language plpgsql
        as $$ begin insert into public.fired values (which()); return null; end $$;
    create constraint trigger later after insert on public.parent
        deferrable initially deferred for each row execute function public.note();
    create function public.go_own() returns text language plpgsql stable
        as $$ begin perform set_config('search_path', 'own', false); return ''; end $$;
    create procedure public.ends() language plpgsql
        as $$ begin commit; perform set_config('search_path', 'own', false); rollback; end $$;
    create function public.stay() returns text language plpgsql set search_path to own
        as $$ begin perform set_config('search_path', 'public', false); return ''; end $$";

/// How a run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// After it found `which()` in these.
    Finding(&'static [&'static str]),
    /// Before it started anything, because of an open transaction.
    Refused,
    Failing(&'static str),
}

use Ends::{Failing, Finding, Refused};

type Step = (Option<&'static str>, &'static str, Ends);

/// Each has a tab of its own.
const SCENARIOS: &[&[Step]] = &[
    &[
        (None, "begin; set local search_path to own", Finding(&[])),
        (Some("sales"), "select 1", Refused),
        (Some("sales"), "commit", Refused),
        (None, WHICH, Finding(&["own"])),
        (None, "commit", Finding(&[])),
        (None, WHICH, Finding(&["public"])),
        (Some("sales"), WHICH, Finding(&["sales"])),
        (None, WHICH, Finding(&["public"])),
    ],
    &[
        (Some("sales"), "set search_path to own", Finding(&[])),
        (Some("sales"), WHICH, Finding(&["own"])),
        (None, WHICH, Finding(&["public"])),
        (Some("sales"), WHICH, Finding(&["sales"])),
    ],
    &[
        (
            Some("sales"),
            "reset all; select which()",
            Finding(&["public"]),
        ),
        (Some("sales"), WHICH, Finding(&["public"])),
    ],
    &[(
        Some("sales"),
        "discard all; select which()",
        Finding(&["public"]),
    )],
    &[
        (
            Some("sales"),
            "begin; insert into public.parent values (1)",
            Finding(&[]),
        ),
        (Some("own"), "commit", Refused),
        (Some("sales"), "commit", Finding(&[])),
        (None, "select at from public.fired", Finding(&["sales"])),
        (None, "truncate public.fired", Finding(&[])),
        (
            Some("own"),
            "insert into public.parent values (2)",
            Finding(&[]),
        ),
        (None, "select at from public.fired", Finding(&["own"])),
    ],
    &[
        (
            Some("sales"),
            "begin; savepoint a; set search_path to own; select which(); rollback to a;
             select which(); set search_path to public; rollback and chain; select which(); commit",
            Finding(&["own", "sales", "sales"]),
        ),
        (Some("sales"), WHICH, Finding(&["sales"])),
    ],
    &[
        (
            Some("sales"),
            "select public.go_own(); select which()",
            Finding(&["own"]),
        ),
        (Some("sales"), WHICH, Finding(&["own"])),
    ],
    &[(
        Some("sales"),
        "call public.ends(); select which()",
        Finding(&["sales"]),
    )],
    &[(
        Some("sales"),
        "select public.stay(); select which()",
        Finding(&["public"]),
    )],
    &[
        (
            Some("sales"),
            "do $$ begin perform set_config('search_path', 'own', false); end $$",
            Finding(&[]),
        ),
        (Some("sales"), WHICH, Finding(&["own"])),
        (Some("public"), WHICH, Finding(&["public"])),
    ],
    &[
        (Some("sales"), "begin; select 1 / 0", Failing("22012")),
        (None, "rollback", Refused),
        (Some("sales"), WHICH, Failing("25P02")),
        (Some("sales"), "rollback", Finding(&[])),
        (None, WHICH, Finding(&["public"])),
    ],
    &[
        (None, "set client_encoding to latin1", Finding(&[])),
        (Some("é"), WHICH, Finding(&["own"])),
    ],
    &[
        (Some("sales"), "prepare p as select which()", Finding(&[])),
        (Some("own"), "execute p", Failing("26000")),
    ],
    &[
        (
            Some("moving"),
            "select which(); alter schema moving rename to moved; select which()",
            Failing("42883"),
        ),
        (Some("moving"), WHICH, Failing("42883")),
    ],
    &[
        (
            Some("sales"),
            "set session authorization reader; select which()",
            Finding(&["sales"]),
        ),
        (None, WHICH, Finding(&["public"])),
    ],
];

fn found(outcome: &Outcome) -> Vec<String> {
    let values = outcome.rows.iter().flatten();
    let names = ["public", "sales", "own"];
    let found = values.flat_map(|value| {
        let is_it = move |name: &&str| *value == Value::Text((*name).to_owned());
        names.into_iter().filter(is_it)
    });
    found.map(str::to_owned).collect()
}

fn risk_in(schema: &str) -> Risk {
    match schema {
        "public" => Read,
        _ => Change,
    }
}

impl Console {
    async fn with_schemas(server: &Server) -> Self {
        let console = Self::open(server).await;
        console.setup(SETUP).await;
        console
    }

    fn request_in(&self, schema: Option<&str>, source: &str) -> RunRequest {
        RunRequest {
            schema: schema.map(str::to_owned),
            ..self.request(source)
        }
    }

    async fn run_in(&self, schema: Option<&str>, source: &str) -> Outcome {
        self.run_request(self.request_in(schema, source)).await
    }

    async fn ask_in(&self, schema: Option<&str>, source: &str) -> Result<Prepared, EngineError> {
        let place = Some(Place {
            tab: self.tab,
            schema,
        });
        let request = PrepareRequest { source, place };
        self.session.prepare(request).await
    }

    async fn foreseen(&self, schema: Option<&str>) -> Risk {
        let prepared = self.ask_in(schema, WHICH).await.unwrap();
        prepared.operations[0].risk
    }

    /// Asks before it runs, as on production, and compares the two.
    async fn step(&self, (schema, source, ends): Step) {
        let asked = self.ask_in(schema, source).await;
        let gate = Admits::first(usize::MAX);
        let request = RunRequest {
            gate: gate.clone(),
            ..self.request_in(schema, source)
        };
        let outcome = self.run_request(request).await;
        let calls: Vec<_> = gate
            .asked()
            .into_iter()
            .filter(|it| it.source == WHICH)
            .collect();
        match ends {
            Finding(expected) => {
                assert_eq!(outcome.result.as_ref().err(), None, "{source}");
                assert_eq!(found(&outcome), expected, "{source}");
                if !calls.is_empty() {
                    let risks: Vec<_> = calls.iter().map(|it| it.risk).collect();
                    let expected: Vec<_> = expected.iter().map(|it| risk_in(it)).collect();
                    assert_eq!(risks, expected, "{source}");
                }
            }
            Refused => {
                assert!(
                    matches!(outcome.result, Err(EngineError::Unsupported(_))),
                    "{source}"
                );
                assert_eq!(outcome.started, 0);
                assert!(
                    matches!(asked, Err(EngineError::Unsupported(_))),
                    "{source}"
                );
            }
            Failing(code) => assert_eq!(outcome.code(), code, "{source}"),
        }
        if source == WHICH {
            if ends == Failing("25P02") {
                let refused = asked.err();
                assert!(
                    matches!(&refused, Some(EngineError::Query { code: Some(code), .. }) if code == "25P02"),
                    "{refused:?}"
                );
            } else {
                assert_eq!(asked.unwrap().operations[0].risk, calls[0].risk);
            }
        }
    }
}

fn is_no_schema(result: &Result<impl Sized, EngineError>) -> bool {
    matches!(result, Err(EngineError::Query { code: Some(code), .. }) if code == "3F000")
}

async fn each_schema_has_its_own_labels(server: Server) {
    let console = Console::with_schemas(&server).await;
    for (schema, expected) in [
        (None, "public"),
        (Some("sales"), "sales"),
        (Some("public"), "public"),
        (Some("own"), "own"),
        (None, "public"),
    ] {
        let asked = console.ask_in(schema, WHICH).await.unwrap();
        assert_eq!(asked.operations[0].risk, risk_in(expected));
        assert_eq!(found(&console.run_in(schema, WHICH).await), [expected]);
        let read_only = RunRequest {
            read_only: true,
            ..console.request_in(schema, WHICH)
        };
        assert_eq!(found(&console.run_request(read_only).await), [expected]);
    }
}

async fn a_tab_stays_as_postgres_leaves_it(server: Server) {
    let console = Console::with_schemas(&server).await;
    console
        .setup(
            "create role reader; grant usage on schema sales to reader;
             create schema \"é\"; create function \"é\".which() returns text language plpgsql
                 as $$ begin return 'own'; end $$;
             create schema moving; create function moving.which() returns text language plpgsql
                 as $$ begin return 'own'; end $$",
        )
        .await;
    for steps in SCENARIOS {
        let tab = console.other_tab();
        for step in *steps {
            tab.step(*step).await;
        }
        tab.session.close_tab(tab.tab).await;
    }
}

async fn names_that_need_care(server: Server) {
    let console = Console::open(&server).await;
    for name in [
        "a.b",
        "a,b",
        "a b",
        " a",
        "Sales",
        "it's",
        "say \"hi\"",
        "\"",
        "$1",
        "é",
        "select",
        "public, sales",
        "back\\slash",
    ] {
        let quoted = format!("\"{}\"", name.replace('"', "\"\""));
        console
            .setup(&format!(
                "create schema {quoted}; create table {quoted}.place as select 7 as id"
            ))
            .await;
        let tab = console.other_tab();
        let outcome = tab.run_in(Some(name), "select id from place").await;
        assert_eq!(outcome.rows, [[Value::Int32(7)]], "{name}");
        let asked = tab.ask_in(Some(name), "delete from place").await.unwrap();
        assert_eq!(asked.operations[0].objects[0].path[1..], [name, "place"]);
    }
}

async fn schemas_that_cannot_be_used(server: Server) {
    let console = Console::with_schemas(&server).await;
    let long = "x".repeat(70);
    console
        .setup(&format!(
            "create schema \"{long}\"; create schema {USER}; create schema hidden;
             create role limited login password 'secret';
             create function sales.current_schema() returns name language sql
                 as $$ select 'missing'::name $$;
             create function sales.set_config(text, text, bool) returns text language sql
                 as $$ select $2 $$;
             create domain sales.text as pg_catalog.int4;
             alter role {USER} set search_path to sales, pg_catalog"
        ))
        .await;
    let console = Console::open(&server).await;
    for name in [
        "missing",
        "",
        " ",
        "$user",
        "\"$user\"",
        "pg_temp",
        "public,sales",
        "\"sales\"",
        "SALES",
        "nul\0",
        &long,
    ] {
        let outcome = console.run_in(Some(name), "select 1").await;
        assert_eq!(outcome.started, 0, "{name}");
        assert!(outcome.result.is_err(), "{name}");
        assert_eq!(
            is_no_schema(&outcome.result),
            !name.contains('\0'),
            "{name}"
        );
        assert!(console.ask_in(Some(name), "select 1").await.is_err());
    }
    let shadowed = console.run_in(Some("own"), WHICH).await;
    assert_eq!(found(&shadowed), ["own"]);
    let mut request = plain(&server);
    request.connection.target.user = Some("limited".to_owned());
    request.credentials = FixedPassword::new("secret");
    let limited = Console::connect(request).await.unwrap();
    let hidden = limited.run_in(Some("hidden"), "select 1").await;
    assert!(is_no_schema(&hidden.result));
}

async fn another_schema_starts_afresh(server: Server) {
    let console = Console::with_schemas(&server).await;
    let pid = async |schema| console.run_in(schema, CONNECTION).await.rows;
    let first = pid(None).await;
    console.setup("create temp table here (id int)").await;
    assert_eq!(pid(None).await, first);
    let second = pid(Some("sales")).await;
    assert_ne!(second, first);
    assert_eq!(pid(Some("sales")).await, second);
    let gone = "select count(*) from pg_stat_activity where application_name = 'DataWicket tests'";
    // For labels, and the tab's own.
    assert_eq!(
        console.run_in(Some("sales"), gone).await.rows,
        [[Value::Int64(2)]]
    );
    let lost = console.run_in(None, "select * from here").await;
    assert_eq!(lost.code(), "42P01");

    console.setup("create table orders (id int)").await;
    console.setup("begin; insert into orders values (1)").await;
    let before = console.value(TRANSACTION_ID).await;
    let refused = console.run_in(Some("sales"), "select 1").await;
    assert!(matches!(refused.result, Err(EngineError::Unsupported(_))));
    assert_eq!(console.value(TRANSACTION_ID).await, before);
    console.setup("commit").await;
    let kept = console
        .run_in(Some("public"), "select count(*) from orders")
        .await;
    assert_eq!(kept.rows, [[Value::Int64(1)]]);
}

async fn a_question_sees_what_earlier_runs_did(server: Server) {
    let console = Console::with_schemas(&server).await;
    console
        .setup(
            "create role seller; grant all on schema sales to seller;
             alter role seller set search_path to sales;
             create view public.report as select 1 as id; create sequence public.counter",
        )
        .await;
    let tab = console.other_tab();
    tab.setup("set search_path to own").await;
    assert_eq!(tab.foreseen(None).await, Change);
    assert_eq!(console.foreseen(None).await, Read, "another tab");

    // `"$user"` comes first on the server's own path.
    console
        .setup("create schema seller; grant usage on schema seller to seller")
        .await;
    console
        .setup(
            "create function seller.which() returns text language plpgsql
                 as $$ begin return 'own'; end $$",
        )
        .await;
    let tab = console.other_tab();
    assert_eq!(tab.foreseen(None).await, Read);
    tab.setup("set role seller").await;
    assert_eq!(tab.foreseen(None).await, Change);

    let tab = console.other_tab();
    let report = "select * from report";
    let risk = async || tab.ask_in(None, report).await.unwrap().operations[0].risk;
    assert_eq!(risk().await, Read, "the one in public");
    tab.setup("create temp view report as select nextval('counter') as id")
        .await;
    assert_ne!(risk().await, Read, "the temporary one");
}

async fn a_question_leaves_the_transaction_as_it_was(server: Server) {
    let console = Console::with_schemas(&server).await;
    console
        .setup("begin; savepoint datawicket_question; set local search_path to own; set local jit to on")
        .await;
    let settings = "select string_agg(name || setting, ',' order by name) from pg_settings";
    let before = (
        console.value(TRANSACTION_ID).await,
        console.value(settings).await,
    );
    assert_eq!(console.foreseen(None).await, Change);
    let after = (
        console.value(TRANSACTION_ID).await,
        console.value(settings).await,
    );
    assert_eq!(after, before);
    // The user's own one, which has the same name.
    console.setup("rollback to datawicket_question").await;
    assert_eq!(console.foreseen(None).await, Read);
    console.setup("rollback").await;

    console.run("begin; select 1 / 0").await;
    let failed = console.ask_in(None, "rollback; select which()").await;
    assert!(matches!(failed, Err(EngineError::Query { code: Some(code), .. }) if code == "25P02"));
    let alone = console.ask_in(None, "rollback").await.unwrap();
    assert_eq!(alone.operations.len(), 1);
    console.setup("rollback").await;
}

/// Labels look at the policies of tables.
const HOLD_LABELS_UP: &str = "begin; lock table pg_catalog.pg_policy in access exclusive mode";

async fn a_question_that_is_stopped_harms_nothing(server: Server) {
    let console = Console::with_schemas(&server).await;
    let holder = Console::open(&server).await;
    let are_held_up = async |expected| {
        let count = "select count(*) from pg_stat_activity where wait_event_type = 'Lock'";
        let reached = async {
            while holder.value(count).await != Value::Int64(expected) {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(30), reached).await.unwrap();
    };
    for start in [
        "set search_path to own",
        "begin; set local search_path to own",
    ] {
        let tab = console.other_tab();
        let connection = tab.value(CONNECTION).await;
        // Neither needs a lookup, whose locks would stay until the transaction ends.
        tab.setup(start).await;
        holder.setup(HOLD_LABELS_UP).await;
        tokio::select! {
            _ = tab.ask_in(None, WHICH) => panic!("it is held up"),
            () = are_held_up(1) => {}
        }
        are_held_up(0).await;
        let too_long = tab.ask_in(None, WHICH).await;
        assert!(matches!(too_long, Err(EngineError::TimedOut(_))));
        are_held_up(0).await;
        holder.setup("rollback").await;
        assert_eq!(tab.value(CONNECTION).await, connection);
        assert_eq!(found(&tab.run(WHICH).await), ["own"]);
        assert_eq!(tab.foreseen(None).await, Change);
    }
}

async fn a_question_waits_for_its_turn(server: Server) {
    let console = Console::with_schemas(&server).await;
    let (front, _) = console.start(NEVER_ENDS_UNREAD).await;
    let given_up = timeout(Duration::from_millis(100), console.ask_in(None, WHICH)).await;
    assert!(given_up.is_err());
    let (set, _) = console.start("set search_path to own").await;
    let session = Arc::clone(&console.session);
    let waiting = tokio::join!(
        console.ask_in(None, WHICH),
        Outcome::of(front),
        Outcome::of(set)
    );
    let asked = waiting.0.unwrap();
    assert_eq!(asked.operations[0].risk, Change);

    let (front, _) = console.start(NEVER_ENDS_UNREAD).await;
    let closed = async {
        sleep(Duration::from_millis(100)).await;
        soon(session.close_tab(console.tab)).await;
    };
    let (asked, ()) = tokio::join!(soon(console.ask_in(None, WHICH)), closed);
    assert_eq!(asked, Err(EngineError::Cancelled));
    drop(front);
}

/// Otherwise the next run would start outside the transaction that the person opened.
async fn a_transaction_that_a_question_lost_is_reported(server: Server) {
    for asks_again in [false, true] {
        let relay = Relay::before((&server, Silent::AtRollback)).await;
        let console = relay.console(&server).await;
        console.setup("begin").await;
        let asked = console.ask_in(None, "select 1").await;
        assert!(matches!(asked, Err(EngineError::TimedOut(_))));
        if asks_again {
            let asked = console.ask_in(None, "commit").await;
            assert_eq!(asked, Err(EngineError::Lost));
        } else {
            let next = console.run("commit").await;
            assert_eq!(next.result, Err(EngineError::Lost));
            assert_eq!(next.started, 0);
        }
        console.setup("select 1").await;
    }
}

async fn a_run_stays_on_the_connection_it_expects(server: Server) {
    let console = Console::with_schemas(&server).await;
    let expecting = |on| RunRequest {
        on,
        ..console.request(WHICH)
    };
    let refused = async |on| {
        let outcome = console.run_request(expecting(on)).await;
        assert_eq!(outcome.result, Err(EngineError::Reconnected));
        assert_eq!(outcome.started, 0);
    };
    let asked = async |source| console.ask_in(None, source).await.unwrap().on;

    let first = asked(WHICH).await;
    assert!(first.is_some());
    assert_eq!(asked("commit").await, first);
    assert_eq!(console.run_request(expecting(first)).await.on, first);
    let partly = console.run("select 1; select 1 / 0").await;
    assert_eq!((partly.on, partly.code()), (first, "22012"));

    let elsewhere = RunRequest {
        on: first,
        ..console.request_in(Some("sales"), WHICH)
    };
    let outcome = console.run_request(elsewhere).await;
    assert_eq!(outcome.result, Err(EngineError::Reconnected));

    console.run_in(Some("sales"), "select 1").await;
    refused(first).await;
    let second = asked(WHICH).await;
    assert_ne!(second, first);
    console.session.close_tab(console.tab).await;
    refused(second).await;
    refused(second).await;
    assert_eq!(
        found(&console.run_request(expecting(None)).await),
        ["public"]
    );
}

/// The path that `set local` chose ends there too.
async fn a_question_does_not_look_past_the_end_of_a_transaction(server: Server) {
    let console = Console::with_schemas(&server).await;
    console
        .setup("set search_path to own; begin; savepoint a; set local search_path to public")
        .await;
    assert_eq!(console.foreseen(None).await, Read);
    for end in ["commit", "rollback", "rollback to a"] {
        let source = format!("{WHICH}; {end}; {WHICH}; create table later (id int)");
        let asked = console.ask_in(None, &source).await.unwrap().operations;
        let risks: Vec<_> = asked.iter().map(|it| it.risk).collect();
        assert_eq!(risks, [Read, High, High, High], "{end}");
    }
    let source = format!("savepoint b; release b; {WHICH}");
    let asked = console.ask_in(None, &source).await.unwrap().operations;
    assert_eq!(asked[2].risk, Read);
}

/// Otherwise the question says Read for a call that then finds the one that changes data.
async fn a_question_does_not_trust_names_that_the_source_moves(server: Server) {
    let console = Console::with_schemas(&server).await;
    console
        .setup("create role seller; create procedure nothing() language sql as ''")
        .await;
    let after = async |first: &str| {
        let source = format!("{first}; {WHICH}");
        let asked = console.ask_in(Some("public"), &source).await.unwrap();
        asked.operations.last().unwrap().risk
    };
    for moves in [
        "set search_path to own",
        "set local \"Search_Path\" to own",
        "reset search_path",
        "reset all",
        "set role seller",
        "reset session authorization",
        "discard all",
        "discard temp",
        "select set_config('search_path', 'own', false)",
        "do 'begin set search_path to own; end'",
        "call nothing()",
        "drop view if exists report",
        "create temp view report as select 1 as id",
        "create or replace function which() returns text language sql volatile as 'select null'",
        "alter function sales.which() rename to other",
        "alter function sales.which() set schema public",
        "drop owned by seller",
        &format!("select 1 -- {}", "x".repeat(200_000)),
    ] {
        assert_eq!(after(moves).await, High, "{moves:.80}");
    }
    for stays in [
        "begin",
        "commit",
        "savepoint a; release a",
        "set statement_timeout to 1000",
        "delete from orders",
        "truncate orders",
    ] {
        assert_eq!(after(stays).await, Read, "{stays}");
    }
}

async fn without_a_schema_nothing_is_added(server: Server) {
    let console = Console::with_schemas(&server).await;
    let others = Console::open(&server).await;
    let count = "select count(*) from pg_stat_activity where application_name = 'DataWicket tests'";
    let Value::Int64(before) = others.value(count).await else {
        panic!("a count");
    };
    let tab = console.other_tab();
    // As agents ask, without holding a connection for the tab.
    tab.prepare(WHICH).await;
    assert_eq!(others.value(count).await, Value::Int64(before));
    tab.ask_in(None, WHICH).await.unwrap();
    assert_eq!(others.value(count).await, Value::Int64(before + 1));
    let source = "select source from pg_settings where name = 'search_path'";
    assert_eq!(tab.value(source).await, Value::Text("default".to_owned()));
    assert_eq!(others.value(count).await, Value::Int64(before + 1));
    let names = console.session.completion_data(None).await.unwrap();
    console.run_in(Some("sales"), WHICH).await;
    let after = console.session.completion_data(None).await.unwrap();
    assert_eq!(after.search_path, names.search_path);
}

async fn a_run_that_was_stopped_or_lost(server: Server) {
    let console = Console::with_schemas(&server).await;
    let watching = Console::open(&server).await;
    let request = console.request_in(Some("sales"), "select which(); select pg_sleep(600)");
    let cancel = request.cancel.clone();
    let stop = async {
        let asleep = "select count(*) from pg_stat_activity where wait_event = 'PgSleep'";
        while watching.value(asleep).await == Value::Int64(0) {}
        cancel.cancel();
    };
    let (outcome, ()) = tokio::join!(console.run_request(request), stop);
    assert_eq!(outcome.result, Err(EngineError::Cancelled));
    let cut = "select pg_terminate_backend(pg_backend_pid())";
    assert!(console.run_in(Some("sales"), cut).await.result.is_err());
    // On a new connection.
    for (schema, expected) in [(Some("sales"), "sales"), (None, "public")] {
        assert_eq!(found(&console.run_in(schema, WHICH).await), [expected]);
    }
}
