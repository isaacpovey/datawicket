use datawicket_core::value::Value::{Int32, Int64, Null};

use crate::support::{document, prints, run_with};

/// Each sends something with an `undefined` in it, and is told where it is.
const CASES: &[(&str, &str)] = &[
    ("shop.send(undefined)", "filter"),
    ("shop.send({}, undefined)", "options"),
    ("shop.send({}, {}, undefined)", "an extra argument"),
    ("shop.send({ _id: undefined })", "filter._id"),
    ("const user = {}; shop.send({ _id: user.id })", "filter._id"),
    (
        "shop.send({ a: { b: [1, { c: undefined }] } })",
        "filter.a.b[1].c",
    ),
    ("shop.send({ 'a b': undefined })", "filter[\"a b\"]"),
    ("shop.send([undefined])", "filter[0]"),
    ("shop.send([1, , 3])", "filter[1]"),
    ("shop.send(new Array(2))", "filter[0]"),
    (
        "shop.send({ $in: [1].concat([undefined]) })",
        "filter.$in[1]",
    ),
    (
        "shop.send({ get _id() { return undefined } })",
        "filter._id",
    ),
    ("shop.send({ get _id() {} })", "filter._id"),
    ("shop.send({ set _id(value) {} })", "filter._id"),
    ("shop.send({ ...{ _id: undefined } })", "filter._id"),
    (
        "shop.send(Object.assign({}, { _id: undefined }))",
        "filter._id",
    ),
    (
        "shop.send(Object.create(null, { a: { enumerable: true } }))",
        "filter.a",
    ),
    (
        "shop.send({ _id: void 0, toJSON() { return { _id: 1 } } })",
        "filter._id",
    ),
    (
        "const a = [1]; Object.defineProperty(a, 0, { get() {} }); shop.send(a)",
        "filter[0]",
    ),
    ("shop.table(undefined)", "name"),
    ("shop.orders.find({ _id: undefined })", "filter._id"),
    (
        "shop.send({ ['x'.repeat(400)]: undefined })",
        "filter.xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx…",
    ),
    // The first read is what counts
    (
        "let reads = 0; shop.send({ get a() { return reads++ ? 1 : undefined } })",
        "filter.a",
    ),
];

#[tokio::test]
async fn undefined_never_reaches_the_host() {
    for (source, path) in CASES {
        let shop = Default::default();
        let caught = format!(
            "try {{ {source} }} catch (e) {{
                print(e instanceof TypeError, e.message.startsWith({path:?} + ' '))
            }}"
        );
        let ended = run_with(&caught, &shop).await;

        assert_eq!(ended.prints, ["true true"], "{source}");
        assert!(!shop.methods().contains(&"send"), "{source}");
        assert!(!shop.methods().contains(&"find"), "{source}");
    }
}

/// Each would become an emptier object, which could match more than was meant.
#[tokio::test]
async fn objects_that_would_lose_fields_are_refused() {
    let refused = [
        "new Proxy({ _id: 1 }, {})",
        "new Proxy([1], {})",
        "new (class { _id = 1 })()",
        "Object.create({ _id: 1 })",
        "Object.defineProperty({}, '_id', { value: 1 })",
        "{ [Symbol('id')]: 1 }",
        "new Map([['_id', 1]])",
        "new Set([1])",
        "new Error('x')",
        "new Number(1)",
        "new String('a')",
        "new Uint8Array(2)",
        "() => 1",
        "Symbol('x')",
        "Promise.resolve(1)",
        "shop",
        "shop.orders",
        "new Date(NaN)",
        "'\\ud800'",
        "{ '\\udc00': 1 }",
        "2n ** 64n",
        "Object.setPrototypeOf({ _id: 1 }, Date.prototype)",
        "Object.setPrototypeOf({ _id: 1 }, RegExp.prototype)",
        "Object.setPrototypeOf({ _id: 1 }, ObjectId.prototype)",
        "Object.assign([1], { _id: 1 })",
        "Object.assign([1], { [Symbol('id')]: 1 })",
        "Object.defineProperty([1], '_id', { value: 1 })",
        "Object.assign(new Date(0), { _id: 1 })",
        "Object.assign(/a/, { _id: 1 })",
        "Object.assign(NumberLong(1), { _id: 1 })",
        "Object.setPrototypeOf(new (class { #id = 1 })(), null)",
        "Object.setPrototypeOf(new (class { #id() {} })(), Object.prototype)",
        "new (class extends Array { #id = 1 })()",
        "(Object.prototype[1] = 'inherited', Object.assign([1, , 3], { _id: 1 }))",
        "JSON.rawJSON('1')",
    ];
    for value in refused {
        for source in [
            format!("shop.send({value})"),
            format!("shop.send({{ a: [{value}] }})"),
        ] {
            let shop = Default::default();
            let caught =
                format!("try {{ {source} }} catch (e) {{ print(e instanceof TypeError) }}");
            assert_eq!(run_with(&caught, &shop).await.prints, ["true"], "{source}");
            assert!(!shop.methods().contains(&"send"), "{source}");
        }
    }
}

#[tokio::test]
async fn an_object_cannot_pass_for_a_plain_one() {
    let special = [
        "new Date(0)",
        "/a/",
        "new Map([['a', 1]])",
        "new Set([1])",
        "new WeakMap()",
        "new WeakSet()",
        "new WeakRef({})",
        "new FinalizationRegistry(() => {})",
        "new ArrayBuffer(2)",
        "new SharedArrayBuffer(2)",
        "new Uint8Array(0)",
        "new DataView(new ArrayBuffer(2))",
        "new DisposableStack()",
        "new AsyncDisposableStack()",
        "new DOMException('a')",
        "new Error('a')",
        "Object(1)",
        "Object('')",
        "Object(true)",
        "Object(1n)",
        "Object(Symbol('a'))",
        "Promise.resolve(1)",
        "() => 1",
        "shop",
        "shop.orders",
    ];
    for value in special {
        for prototype in ["null", "Object.prototype"] {
            let source = format!(
                "const seen = []; Error.prepareStackTrace = () => seen.push(1);
                const value = Object.setPrototypeOf({value}, {prototype});
                try {{ shop.send({{ value }}) }} catch (e) {{ print(e instanceof TypeError) }}"
            );
            let shop = Default::default();
            assert_eq!(run_with(&source, &shop).await.prints, ["true"], "{source}");
            assert!(!shop.methods().contains(&"send"), "{source}");
        }
    }
}

/// The value is kept outside the object, so nothing is lost.
#[tokio::test]
async fn a_value_object_is_sent_whatever_its_prototype_is() {
    let source = "const id = NumberLong('5');
        shop.send(Object.setPrototypeOf(id, null));
        shop.send(Object.setPrototypeOf(id, Object.prototype))";
    let shop = Default::default();
    run_with(source, &shop).await;
    assert_eq!(shop.arguments(), [Int64(5), Int64(5)]);
}

#[tokio::test]
async fn a_value_is_read_once() {
    let source = "let reads = 0;
        shop.send({ get a() { reads++; return reads > 1 ? undefined : 5 }, b: null });
        print(reads)";
    let shop = Default::default();
    let ended = run_with(source, &shop).await;

    assert_eq!(ended.prints, ["1"]);
    assert_eq!(
        shop.arguments(),
        [document(&[("a", Int32(5)), ("b", Null)])]
    );
}

#[tokio::test]
async fn an_array_that_shrinks_while_it_is_read_has_holes() {
    let source = "const a = [0, 1, 2];
        Object.defineProperty(a, 0, { get() { a.length = 1; return 0 }, configurable: true });
        try { shop.send(a) } catch (e) { print(e.message.startsWith('filter[1] ')) }";
    assert_eq!(prints(source).await, ["true"]);
}
