use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use datawicket_core::{
    engine::{EngineError, Refusal},
    value::Value::{self, Int32},
};
use datawicket_js::{Global, ScriptError, run};

use crate::support::{
    Shop, ShopObject, collect, document, prints, request, run_script, run_with, text,
};

const DENIED: ScriptError = ScriptError::StoppedByHost(EngineError::Refused(Refusal::Denied));

#[tokio::test]
async fn a_computed_method_reaches_the_host_under_its_own_name() {
    let shop = Default::default();
    let ended = run_with("const m = 're' + 'move'; shop.orders[m]({});", &shop).await;

    assert_eq!(ended.outcome, Err(DENIED));
    assert_eq!(shop.methods(), ["table", "remove"]);
}

#[tokio::test]
async fn a_call_behind_a_condition_reaches_the_host() {
    let shop = Default::default();
    let ended = run_with("if (true) { shop.send({ a: 1 }); }", &shop).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(shop.arguments(), [document(&[("a", Int32(1))])]);
}

#[tokio::test]
async fn nothing_runs_after_a_refusal() {
    let sources = [
        "shop.echo(1); shop.remove({}); shop.echo(2);",
        "shop.echo(1); try { shop.remove({}) } catch { shop.echo(2) } finally { shop.echo(3) }",
        "shop.echo(1); while (true) { try { shop.remove({}) } catch {} }",
        "shop.echo(1); (async () => shop.remove({}))().catch(() => shop.echo(2));",
        "shop.echo(1); [1, 2].forEach(() => { try { shop.remove({}) } catch {} });",
    ];
    for source in sources {
        let shop = Default::default();
        let ended = run_with(source, &shop).await;
        assert_eq!(ended.outcome, Err(DENIED), "{source}");
        assert_eq!(shop.methods(), ["echo", "remove"], "{source}");
        assert_eq!(ended.values(), [&Int32(1)], "{source}");
    }
}

/// Each would like to run on after the refusal, inside a search that cannot be interrupted.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_cannot_be_put_off_until_the_time_limit() {
    let long_search = "'a'.repeat(400000).indexOf('a'.repeat(200000) + 'b')";
    let sources = [
        format!("Error.prepareStackTrace = () => {long_search}; shop.remove({{}})"),
        format!(
            "const items = {{ [Symbol.iterator]: () => ({{
                next: () => ({{ value: 1 }}),
                return: () => {long_search},
            }}) }};
            Array.from(items, () => shop.remove({{}}))"
        ),
    ];
    for source in sources {
        let started = Instant::now();
        let ended = run_script(&source).await;
        assert_eq!(ended.outcome, Err(DENIED), "{source}");
        assert!(started.elapsed() < Duration::from_secs(1), "{source}");
    }
}

#[tokio::test]
async fn a_failure_ends_the_script_and_keeps_what_came_before() {
    let shop = Default::default();
    let ended = run_with(
        "shop.echo(1); print('a'); shop.fail(); shop.echo(2);",
        &shop,
    )
    .await;

    assert!(matches!(ended.outcome, Err(ScriptError::Thrown { .. })));
    assert_eq!(ended.labels(), ["shop.echo(1)", "print('a')"]);
    assert_eq!(ended.prints, ["a"]);
    assert_eq!(shop.methods(), ["echo", "fail"]);

    let ended = run_script("shop.lose()").await;
    assert_eq!(
        ended.outcome,
        Err(ScriptError::StoppedByHost(EngineError::Lost))
    );
}

#[tokio::test]
async fn a_host_error_can_be_caught() {
    let source = "try { shop.fail() } catch (e) { print(e instanceof Error) } shop.echo(1)";
    let ended = run_script(source).await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, ["true"]);
    assert_eq!(ended.values(), [&Int32(1)]);
}

#[tokio::test]
async fn rows_can_be_looped_over() {
    let cases = [
        "for (const row of shop.orders.find({})) print(row._id)",
        "shop.orders.find({}).forEach(row => print(row._id))",
        "shop.orders.find({}).map(row => row._id).forEach(id => print(id))",
        "for (const id of shop.orders.find({}).map(row => row._id)) print(id)",
        "[...shop.orders.find({})].forEach(row => print(row._id))",
        "shop.orders.find({}).toArray().forEach(row => print(row._id))",
        "for await (const row of shop.orders.find({})) print(row._id)",
        "const rows = shop.orders.find({}); let row; while (row = rows.next()) print(row._id)",
    ];
    for source in cases {
        assert_eq!(prints(source).await, ["1", "2", "3"], "{source}");
    }
    assert_eq!(
        prints("shop.orders.find({}).forEach(printjson)").await,
        ["{ _id: 1 }", "{ _id: 2 }", "{ _id: 3 }"]
    );
}

#[tokio::test]
async fn rows_are_fetched_as_the_loop_goes() {
    let cases = [
        "for (const row of shop.orders.find({})) { shop.echo(row._id); if (row._id === 2) break; }",
        "try { shop.orders.find({}).forEach(row => { shop.echo(row._id); if (row._id === 2) throw 0; }) } catch {}",
    ];
    for source in cases {
        let shop = Default::default();
        run_with(source, &shop).await;
        assert_eq!(
            shop.methods(),
            ["table", "find", "next", "echo", "next", "echo"],
            "{source}"
        );
    }
}

#[tokio::test]
async fn await_on_a_host_result_gives_the_result() {
    let source = "const rows = await shop.orders.find({}).toArray();
        const main = async () => { for (const row of rows) print((await shop.echo(row))._id) };
        await main();";
    assert_eq!(prints(source).await, ["1", "2", "3"]);
}

#[tokio::test]
async fn await_on_a_host_object_calls_nothing() {
    let shop = Default::default();
    let source = "const awaited = await shop; const same = await (async () => shop)();
        print(awaited === shop, same === shop)";
    let ended = run_with(source, &shop).await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, ["true true"]);
    assert_eq!(shop.methods(), [""; 0]);
}

#[tokio::test]
async fn names_that_are_not_methods_are_members() {
    let shop = Default::default();
    let source = "shop.orders.name(); shop['order lines'].name(); shop.table('x').name();
        const { users } = shop; users.name()";
    let ended = run_with(source, &shop).await;

    let names = ["orders", "order lines", "x", "users"].map(text);
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.values(), names.iter().collect::<Vec<_>>());
}

#[tokio::test]
async fn a_method_only_works_on_its_own_class() {
    let sources = [
        "shop.echo.call({}, 1)",
        "shop.echo.call(shop.orders, 1)",
        "shop.orders.find.call(shop, 1)",
        "const { echo } = shop; echo(1)",
        "new shop.echo(1)",
        "shop.orders.missing()",
    ];
    for source in sources {
        let shop = Default::default();
        let caught = format!("try {{ {source} }} catch (e) {{ print(e.name) }}");
        let ended = run_with(&caught, &shop).await;
        assert_eq!(ended.prints, ["TypeError"], "{source}");
        assert!(!shop.methods().contains(&"echo"), "{source}");
    }
    assert_eq!(prints("print(shop.echo.call(shop, 1))").await, ["1"]);
}

#[tokio::test]
async fn global_functions_work_with_and_without_new() {
    let shop = Arc::new(Shop::default());
    let mut with_functions = request("print(echo('a')); echo(5); new echo('b')", &shop);
    with_functions.globals = vec![Global::Functions(Arc::new(ShopObject(Arc::clone(&shop))))];
    let ended = collect(run(with_functions)).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, ["a"]);
    assert_eq!(shop.arguments(), [text("a"), Value::Int32(5), text("b")]);
}
