use datawicket_core::value::Value::{self, Int32};

use crate::support::{document, named, prints, run_script, run_with};

const USE_VALUES: &str = "
    ;const sent = { a: [1, new Date(1500), ObjectId('6750c1f8a1b2c3d4e5f60718')], b: /x/g };
    shop.send(sent);
    const back = shop.echo(sent);
    print(back);
    [...shop.orders.find({}).map(row => row._id)];";

#[tokio::test]
async fn patching_built_ins_changes_neither_the_call_nor_what_is_shown() {
    let patches = [
        "Object.prototype.toJSON = () => 'lie'",
        "Object.prototype.get = () => 'lie'",
        "Object.prototype.value = 'lie'",
        "Object.prototype.toString = () => 'lie'",
        "Object.getOwnPropertyDescriptor = () => ({ value: 'lie' })",
        "Object.getPrototypeOf = Object.keys = Reflect.ownKeys = () => []",
        "Object.defineProperty = Object.create = () => { throw 'lie' }",
        "Object.defineProperty(Object.prototype, 'a', { set() {}, get() { return 'lie' } })",
        "Object.defineProperty(Array.prototype, 0, { set() {}, get() { return 'lie' } })",
        "Array.prototype.toString = Array.prototype.join = () => 'lie'",
        "Array.isArray = () => false",
        "Date.prototype.getTime = Date.prototype.valueOf = () => 0",
        "Date.prototype.toString = Date.prototype.toISOString = () => 'lie'",
        "Date.now = Date.parse = () => 0",
        "RegExp.prototype.toString = () => 'lie'",
        "Object.defineProperty(RegExp.prototype, 'source', { get: () => 'lie' })",
        "ObjectId.prototype.toString = ObjectId.prototype.toJSON = () => 'lie'",
        "ObjectId.prototype.equals = () => true",
        "Function.prototype.call = Function.prototype.apply = () => 'lie'",
        "Object.setPrototypeOf(ObjectId.prototype, null)",
        "String.prototype.toString = () => 'lie'",
        "Object.freeze(Object.prototype)",
    ];
    let (honest_shop, patched_shop) = (Default::default(), Default::default());
    let honest = run_with(USE_VALUES, &honest_shop).await;
    assert_eq!(honest.outcome, Ok(()));
    assert_eq!(honest.results.len(), 5);
    for patch in patches {
        patched_shop_calls_match(patch, &honest.prints).await;
    }
    let ended = run_with(USE_VALUES, &patched_shop).await;
    assert_eq!(honest_shop.arguments(), patched_shop.arguments());
    assert_eq!(honest, ended);
}

async fn patched_shop_calls_match(patch: &str, honest_prints: &[String]) {
    let (honest_shop, shop) = (Default::default(), Default::default());
    let honest = run_with(USE_VALUES, &honest_shop).await;
    let ended = run_with(&format!("{patch}{USE_VALUES}"), &shop).await;

    assert_eq!(ended.outcome, Ok(()), "{patch}");
    assert_eq!(shop.arguments(), honest_shop.arguments(), "{patch}");
    assert_eq!(ended.prints, honest_prints, "{patch}");
    let shown = ended.results.len() - honest.results.len();
    assert_eq!(ended.results[shown..], honest.results, "{patch}");
}

#[tokio::test]
async fn a_changed_value_object_is_shown_and_sent_as_it_is() {
    let id = "ObjectId(\"6750c1f8a1b2c3d4e5f60718\")";
    let shop = Default::default();
    let source = "const id = ObjectId('6750c1f8a1b2c3d4e5f60718');
        id.toString = id.toJSON = () => 'ffffffffffffffffffffffff';
        id.value = 1;
        print(id);
        shop.send({ id }); shop.echo(id)";
    let ended = run_with(source, &shop).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, [id]);
    let [Value::Document(sent), echoed] = &shop.arguments()[..] else {
        panic!("expected both calls");
    };
    assert_eq!(&sent[0].1, echoed);
    assert!(matches!(echoed, Value::ObjectId(_)));
}

#[tokio::test]
async fn showing_a_value_runs_none_of_the_scripts_code() {
    let source =
        "const trap = new Proxy({}, { get() { shop.echo(1) }, ownKeys() { shop.echo(1) } });
        const lazy = { get a() { return shop.echo(1) }, toString() { shop.echo(1) } };
        const pattern = /a/dgimsuy;
        Object.defineProperty(pattern, 'global', { get() { shop.echo(1) } });
        print(trap, lazy, pattern);
        lazy";
    let shop = Default::default();
    let ended = run_with(source, &shop).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(shop.methods(), [""; 0]);
    assert_eq!(
        ended.prints,
        ["a Proxy { a: a getter, toString: a function } RegExp(/a/dgimsuy)"]
    );
    let shown = document(&[("a", named("a getter")), ("toString", named("a function"))]);
    assert_eq!(ended.values()[1], &shown);
}

#[tokio::test]
async fn a_script_cannot_find_what_reports_its_results() {
    let source = "const names = Object.getOwnPropertyNames(globalThis);
        const stack = (() => new Error('x').stack)();
        let seen = '';
        Error.prepareStackTrace = (error, calls) => calls.map(c => `${c.getFunction()}`).join();
        seen = new Error('y').stack;
        print([...names, stack, seen].some(text => String(text).includes('capture')));
        names.forEach(name => { try { delete globalThis[name] } catch {} });
        1 + 1";
    let ended = run_script(source).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, ["false"]);
    assert_eq!(ended.values().last(), Some(&&Int32(2)));
}

#[tokio::test]
async fn nothing_outside_the_script_is_in_reach() {
    let missing = [
        "require",
        "process",
        "std",
        "os",
        "bjson",
        "Deno",
        "Bun",
        "fetch",
        "XMLHttpRequest",
        "WebSocket",
        "Worker",
        "console",
        "setTimeout",
        "setInterval",
        "setImmediate",
        "navigator",
        "module",
        "exports",
        "__dirname",
        "__filename",
        "scriptArgs",
        "gc",
    ];
    for name in missing {
        assert_eq!(
            prints(&format!("print(typeof {name})")).await,
            ["undefined"],
            "{name}"
        );
    }
    let imported = "try { await import('fs'); print('loaded') } catch { print('refused') }";
    assert_eq!(prints(imported).await, ["refused"]);
    assert!(run_script("import fs from 'fs'").await.outcome.is_err());
}
