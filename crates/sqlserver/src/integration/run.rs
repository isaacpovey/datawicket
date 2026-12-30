use std::{num::NonZeroU64, time::Duration};

use datawicket_core::{
    engine::{EngineError, Refusal},
    value::Value,
};

use super::{
    console::{Admits, Console, text},
    on_each_version,
    server::Server,
};

on_each_version!(
    several_results,
    a_question_about_the_statement_before,
    leaving_a_read_only_run,
    a_lookup_that_takes_too_long,
    limits,
    a_change_beyond_the_limit_still_happens,
    prints_and_warnings,
    a_tab_keeps_its_state,
    errors,
    where_an_error_is,
    the_gate_sees_each_statement,
    a_script_that_says_more_than_one_thing,
    read_only,
    leaving_rows_with_xact_abort,
    an_error_that_ends_the_transaction,
    many_rows,
);

const MANY: &str = "select top (1000000) row_number() over (order by (select 1)) as id
    from sys.all_columns a cross join sys.all_columns b";

async fn several_results(server: Server) {
    let console = Console::open(&server).await;
    let outcome = console
        .run("select 1 as a; select 'b' as b, null as c")
        .await;
    outcome.result.unwrap();
    assert_eq!(
        outcome.rows,
        [vec![Value::Int32(1)], vec![text("b"), Value::Null]]
    );
    let names: Vec<_> = outcome.columns.iter().map(|column| &*column.name).collect();
    assert_eq!(names, ["b", "c"]);
}

/// The server forgets these at the end of a batch, and a lookup in between would answer them.
async fn a_question_about_the_statement_before(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int identity(7, 1), total int)")
        .await;
    let source = "insert orders values (1); select cast(scope_identity() as int)";
    assert_eq!(console.rows(source).await, [[Value::Int32(7)]]);
    let source = "insert orders values (1), (2); select @@rowcount";
    assert_eq!(console.rows(source).await, [[Value::Int32(2)]]);
}

async fn limits(server: Server) {
    let console = Console::open(&server).await;
    let mut request = console.request(&format!("{MANY}; select 1"));
    request.limits.rows = NonZeroU64::new(10).unwrap();
    let outcome = console.run_request(request).await;
    let summary = outcome.result.unwrap();
    assert_eq!(
        (outcome.rows.len(), summary.returned, summary.truncated),
        (10, 10, true)
    );
    assert_eq!(outcome.started, 2);

    let mut request =
        console.request("select replicate(cast('a' as varchar(max)), 100000) from sys.objects");
    request.limits.bytes = NonZeroU64::new(250_000);
    let outcome = console.run_request(request).await;
    assert!(outcome.result.unwrap().truncated);
    assert_eq!(outcome.rows.len(), 2);
    // The connection is fine afterwards.
    assert_eq!(console.value("select 7").await, Value::Int32(7));
}

async fn a_change_beyond_the_limit_still_happens(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int)").await;
    let mut request = console.request(
        "insert into orders output inserted.id select top (5000) object_id from sys.all_columns",
    );
    request.limits.rows = NonZeroU64::MIN;
    let outcome = console.run_request(request).await;
    assert!(outcome.result.unwrap().truncated);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(5_000)
    );
}

async fn prints_and_warnings(server: Server) {
    let console = Console::open(&server).await;
    let outcome = console
        .run("print 'first'; raiserror('second', 10, 1) with nowait; select sum(a) from (values (1), (null)) v (a)")
        .await;
    outcome.result.unwrap();
    assert_eq!(outcome.notices[..2], ["first", "second"]);
    assert_eq!(outcome.notices.len(), 3);
}

async fn a_tab_keeps_its_state(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int)").await;
    let first = console
        .run("select 1 a into #work; begin tran; insert orders values (1)")
        .await;
    let second = console.run("select * from #work").await;
    assert_eq!(first.on, second.on);
    assert_eq!(second.rows, [[Value::Int32(1)]]);
    let other = console.other_tab();
    assert_eq!(other.run("select * from #work").await.code(), "208");
    console.setup("rollback").await;
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(0)
    );

    console.setup("begin tran; insert orders values (1)").await;
    console.session.close_tab(console.tab).await;
    assert_eq!(
        other.value("select count(*) from orders").await,
        Value::Int32(0)
    );
}

async fn errors(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int primary key)")
        .await;
    for (source, code) in [
        ("select * from nowhere", "208"),
        ("select nothing from orders", "207"),
        ("select 1 / 0", "8134"),
        ("insert orders values (1), (1)", "2627"),
        ("selec 1", "2812"),
        ("select from where", "156"),
        ("raiserror('a', 16, 1)", "50000"),
    ] {
        assert_eq!(console.run(source).await.code(), code, "{source}");
    }
    // What comes after an error does not run.
    let outcome = console.run("select 1 / 0; insert orders values (9)").await;
    assert_eq!(outcome.started, 1);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(0)
    );
}

async fn where_an_error_is(server: Server) {
    let console = Console::open(&server).await;
    for (source, at) in [
        ("select 1;\nselect *\nfrom nowhere", "nowhere"),
        ("select 'é', nothing\nfrom sys.objects", "nothing"),
        ("select 1;\n\nselect 1\nfrom from a", "from from"),
    ] {
        let result = console.run(source).await.result;
        let Err(EngineError::Query { position, .. }) = result else {
            panic!("{source}: {result:?}");
        };
        let position = position.unwrap_or_else(|| panic!("no position for {source}"));
        assert!(source[position..].starts_with(at), "{source} at {position}");
    }
}

async fn the_gate_sees_each_statement(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int)").await;
    let gate = Admits::first(1);
    let mut request = console.request("select 1 insert orders values (1) select 2");
    request.gate = gate.clone();
    let outcome = console.run_request(request).await;
    assert_eq!(outcome.result, Err(Refusal::Denied.into()));
    let asked: Vec<_> = gate.asked().into_iter().map(|asked| asked.source).collect();
    assert_eq!(asked, ["select 1", "insert orders values (1)"]);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(0)
    );
}

async fn a_script_that_says_more_than_one_thing(server: Server) {
    let console = Console::open(&server).await;
    let outcome = console
        .run("declare @a int = 1; select @a; print 'a'; select @a + 1")
        .await;
    outcome.result.unwrap();
    assert_eq!(outcome.rows, [[Value::Int32(1)], [Value::Int32(2)]]);
    assert_eq!(
        (outcome.started, outcome.notices),
        (1, vec!["a".to_owned()])
    );
}

async fn read_only(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); insert orders values (1);\ngo\ncreate procedure archive as delete orders")
        .await;
    let read_only = |source: &str| {
        let mut request = console.request(source);
        request.read_only = true;
        console.run_request(request)
    };
    assert_eq!(read_only("select * from orders").await.rows.len(), 1);
    for source in [
        "delete orders",
        "delete orders where id = 1",
        "exec archive",
        "archive",
        "commit",
        "select * into notes from orders",
        "set nocount on",
        "select 1 commit delete orders",
    ] {
        let result = read_only(source).await.result;
        assert_eq!(result, Err(Refusal::Denied.into()), "{source}");
    }
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(1)
    );
    assert_eq!(console.value("select @@trancount").await, Value::Int32(0));

    // It would be rolled back with the run.
    console.setup("begin tran").await;
    let result = read_only("select 1").await.result;
    assert!(matches!(result, Err(EngineError::Unsupported(_))));
    assert_eq!(console.value("select @@trancount").await, Value::Int32(1));
}

async fn leaving_a_read_only_run(server: Server) {
    let console = Console::open(&server).await;
    console.setup("set xact_abort on").await;
    let mut request = console.request(MANY);
    request.limits.rows = NonZeroU64::MIN;
    request.read_only = true;
    let outcome = console.run_request(request).await;
    assert!(outcome.result.unwrap().truncated);
}

/// The transaction is gone then, which a time limit alone would not say.
async fn a_lookup_that_takes_too_long(server: Server) {
    let console = Console::open(&server).await;
    let theirs = console.other_tab();
    theirs
        .setup("begin tran; create table orders (id int)")
        .await;
    console.setup("begin tran").await;
    let mut request = console.request("select * from orders");
    request.limits.time = std::time::Duration::from_millis(500);
    let outcome = console.run_request(request).await;
    // `Lost` would end the whole session, and with it the transactions of other tabs.
    assert!(matches!(
        outcome.result,
        Err(EngineError::Query { code: None, .. })
    ));
    assert_eq!(console.value("select @@trancount").await, Value::Int32(0));
    assert_eq!(theirs.value("select @@trancount").await, Value::Int32(1));
}

/// Under `xact_abort`, a cancelled read takes the transaction with it.
async fn leaving_rows_with_xact_abort(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int); set xact_abort on; begin tran; insert orders values (1)",
        )
        .await;
    let mut request = console.request(&format!("{MANY}; insert orders values (2)"));
    request.limits.rows = NonZeroU64::MIN;
    let outcome = console.run_request(request).await;
    let count = console.value("select count(*) from orders").await;
    let open = console.value("select @@trancount").await;
    match outcome.result {
        // Then nothing after it ran outside the transaction.
        Err(EngineError::Unsupported(_)) => {
            assert_eq!((count, open), (Value::Int32(0), Value::Int32(0)));
        }
        Ok(_) => assert_eq!((count, open), (Value::Int32(2), Value::Int32(1))),
        Err(error) => panic!("{error:?}"),
    }
}

async fn an_error_that_ends_the_transaction(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); begin tran; insert orders values (1)")
        .await;
    let outcome = console.run("select cast('a' as int)").await;
    assert_eq!(outcome.code(), "245");
    assert_eq!(outcome.notices, ["The open transaction was rolled back."]);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int32(0)
    );
}

async fn many_rows(server: Server) {
    let console = Console::open(&server).await;
    let mut request = console.request(MANY);
    request.limits.rows = NonZeroU64::new(300_000).unwrap();
    request.limits.time = Duration::from_secs(60);
    let outcome = console.run_request(request).await;
    outcome.result.unwrap();
    assert_eq!(outcome.rows.len(), 300_000);
    assert_eq!(outcome.rows[299_999], [Value::Int64(300_000)]);
}
