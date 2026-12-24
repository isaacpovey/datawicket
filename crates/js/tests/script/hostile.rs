use datawicket_core::value::Value::Int32;
use datawicket_js::ScriptError;

use crate::support::{document, named, prints, run_script, run_with};

const USE_VALUES: &str = "
    ;const sent = { a: [1, new Date(1500), ObjectId('6750c1f8a1b2c3d4e5f60718')], b: /x/g };
    shop.send(sent);
    const back = shop.echo(sent);
    print(back);
    const ids = [...shop.orders.find({}).map(row => row._id)];
    (sent)";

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
    let honest_shop = Default::default();
    let honest = run_with(USE_VALUES, &honest_shop).await;
    assert_eq!(honest.outcome, Ok(()));
    assert_eq!(honest.results.len(), 4);
    for patch in patches {
        let shop = Default::default();
        let ended = run_with(&format!("{patch}{USE_VALUES}"), &shop).await;

        assert_eq!(ended.outcome, Ok(()), "{patch}");
        assert_eq!(shop.arguments(), honest_shop.arguments(), "{patch}");
        assert_eq!(ended.prints, honest.prints, "{patch}");
        assert_eq!(ended.results, honest.results, "{patch}");
    }
}

#[tokio::test]
async fn a_changed_value_object_is_shown_as_it_is() {
    let source = "const id = ObjectId('6750c1f8a1b2c3d4e5f60718');
        id.toString = id.toJSON = () => 'ffffffffffffffffffffffff';
        id.value = 1;
        print(id)";
    assert_eq!(
        prints(source).await,
        ["ObjectId(\"6750c1f8a1b2c3d4e5f60718\")"]
    );
}

#[tokio::test]
async fn showing_a_value_runs_none_of_the_scripts_code() {
    let source =
        "const trap = new Proxy({}, { get() { shop.echo(1) }, ownKeys() { shop.echo(1) } });
        const lazy = { get a() { return shop.echo(1) }, toString() { shop.echo(1) } };
        const pattern = /a/dgimsuy;
        Object.defineProperty(pattern, 'global', { get() { shop.echo(1) } });
        Error.prepareStackTrace = () => shop.echo(1);
        const fakes = [Object.create(Date.prototype), Object.create(RegExp.prototype)];
        print(trap, lazy, pattern);
        (lazy)";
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
    assert_eq!(ended.values().last(), Some(&&shown));
}

#[tokio::test]
async fn results_do_not_need_the_scripts_globals() {
    let source = "const a = 1;
        Object.getOwnPropertyNames(globalThis).forEach(name => {
            try { delete globalThis[name] } catch {}
        });
        1 + 1";
    let ended = run_script(source).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.values(), [&Int32(1), &Int32(2)]);
}

#[tokio::test]
async fn a_script_cannot_pass_off_a_value_as_its_last_one() {
    let source = "const a = 1;
        Object.defineProperty(Object.prototype, 'value', { set() {}, get: () => shop.echo(3) });
        1 + 1";
    let shop = Default::default();
    let ended = run_with(source, &shop).await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.values(), [&Int32(1)]);
    assert_eq!(shop.methods(), [""; 0]);
}

#[tokio::test]
async fn reading_the_last_value_runs_none_of_the_scripts_code() {
    let replacements = [
        "new Proxy({}, { getOwnPropertyDescriptor() { shop.echo(1) } })",
        "{ get value() { return shop.echo(1) } }",
        "undefined",
        "1",
    ];
    for replacement in replacements {
        let source = format!(
            "Object.prototype.then = function (resolve) {{
                delete Object.prototype.then;
                Object.defineProperty(Object.prototype, 'value', {{ get: () => shop.echo(1) }});
                resolve({replacement});
            }};
            1 + 1"
        );
        let shop = Default::default();
        let ended = run_with(&source, &shop).await;

        assert_eq!(ended.outcome, Ok(()), "{replacement}");
        assert_eq!(ended.results, [], "{replacement}");
        assert_eq!(shop.methods(), [""; 0], "{replacement}");
    }
}

#[tokio::test]
async fn none_of_the_scripts_code_runs_after_an_error() {
    let source = "Error.prepareStackTrace = () => { shop.echo(1); return '' };
        const a = Object.create(Date.prototype);
        Promise.reject(Object.create(RegExp.prototype))";
    let shop = Default::default();
    let ended = run_with(source, &shop).await;

    assert!(matches!(ended.outcome, Err(ScriptError::Thrown { .. })));
    assert_eq!(shop.methods(), [""; 0]);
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
