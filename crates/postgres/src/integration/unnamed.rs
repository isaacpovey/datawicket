//! Labels of statements that run a function without naming it.

use datawicket_core::operation::Risk::{Change, High, Read};

use super::{console::Console, in_session::EVIL, on_each_version, server::Server};

on_each_version!(
    casts_that_apply_by_themselves,
    casts_that_functions_look_for,
    casts_to_an_array,
    casts_through_text,
    casts_inside_built_in_functions,
    comparisons_that_no_statement_names,
    support_functions_of_an_extension,
    ranges_that_are_made_canonical,
    modifiers_of_a_type,
    statements_without_names,
    casts_of_a_type_that_someone_made,
    types_inside_stored_expressions,
    casts_with_a_built_in_function,
);

async fn casts_that_apply_by_themselves(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create function to_number(status) {EVIL}"
        ))
        .await;
    let source = "select id + status from orders";
    assert_eq!(console.risk(source).await, Read);
    console
        .setup("create cast (status as int) with function to_number(status) as implicit")
        .await;
    assert_eq!(console.risk(source).await, Change);
}

/// Nothing in the statement names the cast. The functions look it up while they run, so neither
/// the statement nor the catalog has to say which types they get.
async fn casts_that_functions_look_for(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create view labels as select json_agg('paid'::status) as label from orders;
             create function latest() returns record language plpgsql stable as
             $$ declare latest record; begin select * into latest from orders; return latest; end $$;
             create function status_to_json(status) returns json language plpgsql volatile as
             $$ begin return '1'; end $$",
        )
        .await;
    let sources = [
        "select row_to_json(o) from orders o",
        "explain select id from orders where to_json('paid'::status)::text = 'x'",
        "select * from labels",
        "explain select * from labels",
        "select row_to_json(s) from pg_stats s",
        "select row_to_json(a) from pg_attribute a",
        "select row_to_json(latest())",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console
        .setup("create cast (status as json) with function status_to_json(status)")
        .await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
}

/// The parser gives the name of the element, and says elsewhere that it is an array.
async fn casts_to_an_array(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create type status as enum ('paid'); create table orders (tags jsonb, note text)")
        .await;
    for (cast, sources) in [
        (
            "jsonb as text[]",
            [
                "select tags::text[] from orders",
                "select tags::text[][] from orders",
            ],
        ),
        (
            "text as int[]",
            [
                "select cast(note as integer[]) from orders",
                "select note::_int4 from orders",
            ],
        ),
        (
            "text as status[]",
            [
                "select note::status[] from orders",
                "select cast(note as status array) from orders",
            ],
        ),
    ] {
        for source in sources {
            assert_eq!(console.risk(source).await, Read, "{cast}: {source}");
        }
        let (from, to) = cast.split_once(" as ").unwrap();
        console
            .setup(&format!(
                "create function to_array({from}) returns {to} language plpgsql volatile as
                 $$ begin return '{{}}'; end $$;
                 create cast ({cast}) with function to_array({from})"
            ))
            .await;
        for source in sources {
            assert_eq!(console.risk(source).await, Change, "{cast}: {source}");
        }
        assert_eq!(console.risk("select * from orders").await, Read, "{cast}");
        console
            .setup(&format!("drop function to_array({from}) cascade"))
            .await;
    }
}

/// The cast itself calls nothing, but the check of the type does.
async fn casts_through_text(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(&format!(
            "create function evil(int) {EVIL};
             create domain checked as int check (evil(value) = 1);
             create type price as (amount checked);
             create table orders (note text)"
        ))
        .await;
    assert_eq!(console.risk("select note from orders").await, Read);
    console
        .setup("create cast (text as price) with inout as implicit")
        .await;
    assert_eq!(console.risk("select note from orders").await, Change);
}

/// `||` and the like turn any value into text with whatever cast there is.
async fn casts_inside_built_in_functions(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create table orders (id int, status status);
             create view labels as select status || '!' as label from orders;
             create view quoted as select quote_literal(status) as label from orders;
             create function to_text(status) returns text language plpgsql volatile as
             $$ begin return 'x'; end $$",
        )
        .await;
    let sources = [
        "select status || '!' from orders",
        "select '!' || status from orders",
        "select quote_literal(status) from orders",
        "select quote_nullable(status) from orders",
        "select * from labels",
        "select * from quoted",
        "explain select id from orders where 'x' || 'paid'::status = 'xpaid'",
        "explain select id from orders where quote_literal('paid'::status) = 'x'",
        "explain select id from orders where quote_nullable('paid'::status) = 'x'",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console
        .setup("create cast (status as text) with function to_text(status)")
        .await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
    assert_eq!(console.risk("select status from orders").await, Read);
}

/// Sorting, an index and the choice of a partition call them.
async fn comparisons_that_no_statement_names(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int);
             create function compare(int, int) returns int language plpgsql immutable as
             $$ begin return btint4cmp($1, $2); end $$;
             create operator class ordered for type int using btree as
             operator 1 <, operator 2 <=, operator 3 =, operator 4 >=, operator 5 >,
             function 1 compare(int, int);
             create index on orders (id ordered)",
        )
        .await;
    let sources = [
        "select id from orders where id < 5",
        "explain select id from orders where id < 5",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console.setup("alter function compare volatile").await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
}

/// PostGIS and pgvector have many that are volatile only because nobody marked them.
async fn support_functions_of_an_extension(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table shops (id int, place point);
             create function compress(internal) returns internal
             language internal volatile as 'gist_point_compress';
             create operator class placed for type point using gist as function 3 compress(internal)",
        )
        .await;
    for source in [
        "select 1",
        "select * from shops",
        "select id from shops order by id",
        "explain select place from shops",
    ] {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
}

/// Such as `[1,3]`, which becomes `[1,4)`. The function can be replaced by another one later.
async fn ranges_that_are_made_canonical(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type nights;
             create function canonical(nights) returns nights
             language internal immutable strict as 'int4range_canonical';
             create type nights as range
             (subtype = int, canonical = canonical, multirange_type_name = many_nights);
             create table bookings (id int, stay nights);
             create table seasons (id int, stays many_nights);
             create view overlap as select '[1,5]'::nights * '[2,3]'::nights = 'empty' as is_empty",
        )
        .await;
    let sources = [
        "select nights(1, 5)",
        "explain select '[1,5]'::nights",
        "explain select '{[1,5]}'::many_nights",
        "select stay * stay from bookings",
        "select stays + stays from seasons",
        "select * from overlap",
        "explain select * from overlap",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console
        .setup(
            "create or replace function canonical(nights) returns nights
             language plpgsql volatile as $$ begin return $1; end $$",
        )
        .await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
    assert_eq!(
        console.risk("select id from bookings limit 1").await,
        Change
    );
    assert_eq!(console.risk("select 1").await, Read);
}

/// The `3` in `price(3)`. The server reads it before it plans anything.
async fn modifiers_of_a_type(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type price;
             create function price_in(cstring) returns price
             language internal immutable strict as 'int4in';
             create function price_out(price) returns cstring
             language internal immutable strict as 'int4out';
             create function digits(cstring[]) returns int language plpgsql immutable as
             $$ begin return 1; end $$;
             create type price
             (input = price_in, output = price_out, typmod_in = digits, like = int4)",
        )
        .await;
    let sources = [
        "select '5'::price(3)",
        "select '{5}'::price(3)[]",
        "explain select '5'::price(3)",
    ];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console.setup("alter function digits volatile").await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
}

/// What counts for every statement counts for these too.
async fn statements_without_names(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create function is_true(numeric) returns bool language plpgsql volatile as
             $$ begin return true; end $$",
        )
        .await;
    let sources = ["select 1 where 1.5", "values (1.5), (true)"];
    for source in sources {
        assert_eq!(console.risk(source).await, Read, "{source}");
    }
    console
        .setup("create cast (numeric as bool) with function is_true(numeric) as implicit")
        .await;
    for source in sources {
        assert_eq!(console.risk(source).await, Change, "{source}");
    }
}

/// Such as the cast from `topogeometry` in PostGIS. Only a statement that can hold such a value
/// can run it, but none of these name the type.
async fn casts_of_a_type_that_someone_made(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create type nights as range (subtype = int, multirange_type_name = many_nights);
             create table orders (status status);
             create table batches (statuses status[]);
             create table bookings (stay nights);
             create table seasons (stays many_nights);
             create table notes (note text);
             create function first_status() returns status language sql stable as
             $$ select 'paid'::status $$",
        )
        .await;
    for (source, statement) in [
        ("status", "select 1 from orders where status"),
        ("status", "select 1 where first_status()"),
        ("status", "select 1 from batches where statuses[1]"),
        ("status[]", "select 1 from orders having array_agg(status)"),
        ("orders", "select 1 from orders o where o"),
        ("orders[]", "select 1 from orders o having array_agg(o)"),
        (
            "many_nights",
            "select 1 from bookings having range_agg(stay)",
        ),
        ("nights", "select 1 from seasons where range_merge(stays)"),
    ] {
        assert_eq!(console.risk(statement).await, Read, "{source}: {statement}");
        console
            .setup(&format!(
                "create function is_true({source}) returns bool language plpgsql volatile as
                 $$ begin return true; end $$;
                 create cast ({source} as bool) with function is_true({source}) as implicit"
            ))
            .await;
        assert_eq!(
            console.risk(statement).await,
            Change,
            "{source}: {statement}"
        );
        for other in ["select 1", "select * from notes"] {
            assert_eq!(console.risk(other).await, Read, "{source}: {other}");
        }
        console
            .setup(&format!("drop function is_true({source}) cascade"))
            .await;
    }
}

/// The server casts the result of such a body when it runs. Only the constant, the cast or the
/// row in there says which type that is.
async fn types_inside_stored_expressions(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create type status as enum ('paid');
             create type label;
             create function label_in(cstring) returns label
             language internal immutable strict as 'textin';
             create function label_out(label) returns cstring
             language internal immutable strict as 'textout';
             create type label (input = label_in, output = label_out, like = text);
             create cast (text as label) without function;
             create table orders (id int);
             create table late_orders () inherits (orders);
             create table notes (note text)",
        )
        .await;
    for (source, body) in [
        ("status", "select 'paid'::status"),
        ("label", "select note::label from notes"),
        ("orders", "select late::orders from late_orders late"),
        ("orders", "select row(1)::orders"),
    ] {
        console
            .setup(&format!(
                "create function is_true({source}) returns bool language plpgsql volatile as
                 $$ begin return true; end $$;
                 create cast ({source} as bool) with function is_true({source}) as assignment;
                 create function first() returns bool language sql stable
                 begin atomic {body}; end"
            ))
            .await;
        assert_eq!(console.risk("select first()").await, Change, "{body}");
        console
            .setup(&format!(
                "drop function first(); drop function is_true({source}) cascade"
            ))
            .await;
    }
}

/// Postgres 14 has no function like this one that an operator can call.
#[tokio::test(flavor = "multi_thread")]
async fn comparisons_with_a_built_in_function() {
    let server = Server::start("18").await;
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (note text);
             create operator === (function = pg_input_is_valid, leftarg = text, rightarg = text);
             create operator <<< (function = text_lt, leftarg = text, rightarg = text)",
        )
        .await;
    let source = "select distinct note from orders order by note using <<<";
    assert_eq!(console.risk(source).await, Read);
    console
        .setup(
            "create operator class named for type text using btree as
             operator 1 <<<, operator 2 <=, operator 3 ===, operator 4 >=, operator 5 >,
             function 1 bttextcmp(text, text)",
        )
        .await;
    assert_eq!(console.risk(source).await, High);
}

async fn casts_with_a_built_in_function(server: Server) {
    let console = Console::open(&server).await;
    assert_eq!(console.risk("select 1::bigint::bool").await, Read);
    let cast = "create cast (bigint as bool) with function pg_try_advisory_lock(bigint)";
    console.setup(cast).await;
    assert_eq!(console.risk("select 1::bigint::bool").await, High);
    assert_eq!(console.risk("select 1::bigint").await, Read);
    console.setup("drop cast (bigint as bool)").await;
    console.setup(&format!("{cast} as implicit")).await;
    assert_eq!(console.risk("select 1::bigint").await, High);
}
