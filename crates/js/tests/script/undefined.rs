use datawicket_core::value::Value::{Int32, Null};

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
