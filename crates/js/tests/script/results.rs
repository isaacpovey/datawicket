use datawicket_core::value::Value::{self, Int32};

use crate::support::{Shop, named, nested, row, run_script, run_with, text};

#[tokio::test]
async fn statements_give_results_in_order() {
    let ended = run_script("shop.echo(1);\nshop.echo(2);\nshop.echo(3);").await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(
        ended.results,
        [
            ("shop.echo(1)".to_owned(), Int32(1)),
            ("shop.echo(2)".to_owned(), Int32(2)),
            ("shop.echo(3)".to_owned(), Int32(3)),
        ]
    );
}

#[tokio::test]
async fn each_kind_of_statement() {
    let cases: &[(&str, &[(&str, Value)])] = &[
        ("", &[]),
        ("// nothing", &[]),
        (";;", &[]),
        ("const a = 1", &[("a", Int32(1))]),
        ("let a = 1, b = 2;", &[("a", Int32(1)), ("b", Int32(2))]),
        ("var a = 1, b", &[("a", Int32(1))]),
        ("const { a } = { a: 1 }", &[]),
        ("const [a] = [1]", &[]),
        ("if (true) { 1 }", &[]),
        ("for (const x of [1, 2]) x;", &[]),
        ("function f() { return 1 }", &[]),
        ("class A {}", &[]),
        ("{ 1 }", &[]),
        ("({ a: 1 }).a", &[("({ a: 1 }).a", Int32(1))]),
        ("1, 2", &[("1, 2", Int32(2))]),
        ("1 // one", &[("1", Int32(1))]),
        ("1 /* one */ ; 2", &[("1", Int32(1)), ("2", Int32(2))]),
        ("1\n2", &[("1", Int32(1)), ("2", Int32(2))]),
        (
            "var a = 1\na\n++a",
            &[("a", Int32(1)), ("a", Int32(1)), ("++a", Int32(2))],
        ),
        ("var a = [1]\n[0]", &[("a", Int32(1))]),
        ("'use strict'", &[("'use strict'", text("use strict"))]),
        // Repeating this one to report it would move every later line
        ("'one \\\n line'", &[]),
        ("undefined", &[("undefined", named("undefined"))]),
        ("print", &[("print", named("a function"))]),
        ("shop", &[("shop", named("a Shop"))]),
        ("Symbol('x')", &[("Symbol('x')", named("a symbol"))]),
        (
            "(async () => 1)()",
            &[("(async () => 1)()", named("a promise"))],
        ),
        (
            "await (async () => 1)()",
            &[("await (async () => 1)()", Int32(1))],
        ),
        ("const a = await 1", &[("a", Int32(1))]),
    ];
    for (source, expected) in cases {
        let ended = run_script(source).await;
        let expected: Vec<_> = expected
            .iter()
            .map(|(label, value)| ((*label).to_owned(), value.clone()))
            .collect();
        assert_eq!(ended.outcome, Ok(()), "{source}");
        assert_eq!(ended.results, expected, "{source}");
    }
}

#[tokio::test]
async fn capturing_does_not_change_what_a_script_means() {
    let cases = [
        // A directive only counts in first place and without parentheses
        (
            "'use strict'; print((function () { return this })())",
            "undefined",
        ),
        (
            "1; 'use strict'; print((function () { return this === globalThis })())",
            "true",
        ),
        (
            "'one'\n'use strict'\nprint((function () { return this })())",
            "undefined",
        ),
        ("print(typeof later); function later() {}", "function"),
        ("print(typeof later); var later = 1", "undefined"),
        ("x = 1; print(globalThis.x)", "1"),
        ("var x = 1; print(globalThis.x)", "1"),
        ("let x = 1; print(globalThis.x)", "undefined"),
        ("const f = () => {}; print(f.name)", "f"),
        ("var i = 0\ni\n++\ni\nprint(i)", "1"),
        ("var x = 4, g = 2\nx /1/ g\nprint(x)", "4"),
        ("eval('var made = 1'); print(made)", "1"),
        ("with ({ y: 1 }) print(y)", "1"),
        (
            "outer: for (;;) { for (;;) break outer }\nprint('out')",
            "out",
        ),
    ];
    for (source, expected) in cases {
        let ended = run_script(source).await;
        assert_eq!(ended.outcome, Ok(()), "{source}");
        assert_eq!(ended.prints, [expected], "{source}");
    }
}

#[tokio::test]
async fn labels_are_one_short_visible_line() {
    let cases = [
        (
            "shop.echo('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
            "shop.echo('aaaaaaaaaaaaaaaaaaaaaaaaaaaa…",
        ),
        ("shop\n    .echo(\n  1\n)", "shop .echo( 1 )"),
        ("'a\u{202e}b' + \"\\n\"", "'a\\u{202e}b' + \"\\n\""),
        ("shop.echo('żółć')", "shop.echo('żółć')"),
    ];
    for (source, label) in cases {
        let ended = run_script(source).await;
        assert_eq!(ended.labels(), [label], "{source}");
        assert!(ended.labels()[0].chars().count() <= 40);
    }
}

#[tokio::test]
async fn a_host_object_at_the_end_gives_its_rows() {
    let shop = Default::default();
    let ended = run_with("shop.orders.find({});\nshop.orders.find({})", &shop).await;

    let rows = Value::Array((1..=3).map(row).collect());
    assert_eq!(ended.values(), [&named("a Rows"), &rows]);
    let to_array = |shop: &Shop| shop.methods().iter().filter(|m| **m == "toArray").count();
    assert_eq!(to_array(&shop), 1);
}

#[tokio::test]
async fn a_result_from_the_host_has_the_same_depth_limit() {
    for (levels, is_whole) in [(100, true), (101, false), (5_000, false)] {
        let ended = run_script(&format!("shop.deep({levels})")).await;
        let made = format!(
            "let deep = []; for (let i = 1; i < {levels}; i++) deep = [deep]; print(); deep"
        );
        let shown = run_script(&made).await;

        assert_eq!(ended.outcome, Ok(()), "{levels}");
        assert_eq!(ended.values().last(), shown.values().last(), "{levels}");
        assert_eq!(*ended.values()[0] == nested(levels), is_whole, "{levels}");
    }
}

#[tokio::test]
async fn only_the_last_expression_fetches_rows() {
    for source in [
        "shop.orders.find({}); { a: 1 }",
        "shop.orders.find({}); const a = 1",
        "const rows = shop.orders.find({})",
        "shop.orders.find({}); if (true) {}",
    ] {
        let shop = Default::default();
        let ended = run_with(source, &shop).await;
        assert_eq!(ended.outcome, Ok(()), "{source}");
        assert_eq!(ended.values()[0], &named("a Rows"), "{source}");
        assert_eq!(shop.methods(), ["table", "find"], "{source}");
    }
}

#[tokio::test]
async fn print_writes_values_as_they_are_typed() {
    let cases = [
        ("print()", ""),
        ("print('a', 1, null, undefined)", "a 1 null undefined"),
        ("print(['a', 1.5, true])", r#"["a", 1.5, true]"#),
        (
            "print({ a: { b: [] }, 'c d': {} })",
            r#"{ a: { b: [] }, "c d": {} }"#,
        ),
        ("print(new Date(0))", r#"ISODate("1970-01-01T00:00:00Z")"#),
        (
            "print({ at: new Date(1500) })",
            r#"{ at: ISODate("1970-01-01T00:00:01.5Z") }"#,
        ),
        ("print(new Date(NaN))", "not a valid date"),
        ("print(/a/gi)", "RegExp(/a/gi)"),
        ("print(new TypeError('no'))", "TypeError: no"),
        (
            "print(1e21, 1e-7, -0, 0.1, NaN, -Infinity)",
            "1e21 1e-7 -0 0.1 NaN -Infinity",
        ),
        ("printjson({ a: 1 })", "{ a: 1 }"),
        ("print({ get a() { return 1 } })", "{ a: a getter }"),
        ("print(new Map())", "not a plain object"),
        ("class P { x = 1 }; print(new P())", "{ x: 1 }"),
        ("const a = [1]; a.push(a); print(a)", "[1, circular]"),
        ("[1, 2].forEach(print)", "1 0 [1, 2]"),
    ];
    for (source, expected) in cases {
        let ended = run_script(source).await;
        assert_eq!(ended.outcome, Ok(()), "{source}");
        assert_eq!(ended.prints[0], expected, "{source}");
    }
}
