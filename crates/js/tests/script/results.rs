use datawicket_core::value::Value::{self, Int32};
use datawicket_js::ScriptError;

use crate::support::{Shop, named, nested, row, run_script, run_with, text};

#[tokio::test]
async fn variables_and_the_last_expression_give_results() {
    let ended = run_script("const a = shop.echo(1);\nshop.echo(2);\nshop.echo(3);").await;

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(
        ended.results,
        [
            ("a".to_owned(), Int32(1)),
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
        ("var a = 1; a = 2; var a = 3", &[("a", Int32(3))]),
        ("const a = undefined", &[]),
        ("const { a } = { a: 1 }", &[]),
        ("const [a] = [1]", &[]),
        ("if (true) { const a = 1 }", &[]),
        ("if (true) { 1 }", &[]),
        ("for (const x of [1, 2]) x;", &[]),
        ("function f() { return 1 }", &[]),
        ("class A {}", &[]),
        ("{ 1 }", &[]),
        ("({ a: 1 }).a", &[("({ a: 1 }).a", Int32(1))]),
        ("1, 2", &[("1, 2", Int32(2))]),
        ("1 // one", &[("1", Int32(1))]),
        ("1; 2;;", &[("2", Int32(2))]),
        ("1; if (true) 2", &[]),
        ("var a = 1\n++a", &[("a", Int32(2)), ("++a", Int32(2))]),
        ("var a = [1]\n[0]", &[("a", Int32(1))]),
        ("var yield = 1", &[("yield", Int32(1))]),
        ("'use strict'", &[("'use strict'", text("use strict"))]),
        ("undefined", &[]),
        ("print()", &[]),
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

/// The parser that finds the labels reads some of these differently from QuickJS.
#[tokio::test]
async fn a_script_runs_exactly_as_it_is_written() {
    let cases: &[(&str, &[i32])] = &[
        (
            "var a = 8, x = 2;
            function half() { var yield = a; yield /x}/.p}throw\"/; dryRun = //\"
            true
            if (!dryRun) shop.echo(1)",
            &[],
        ),
        ("shop.echo(1); let\nx = 1", &[1]),
        ("shop.echo(1); () => {}\n(shop.echo(2))", &[1, 2]),
        ("let n = shop <!-- note; .echo(1)\nn.echo(2)", &[2]),
        ("shop.echo(1)\n--> shop.echo(2)\nshop.echo(3)", &[1, 3]),
        ("const f = shop\n\u{a0}['ec' + 'ho']; f", &[]),
        ("x = 1 // note\u{2028}shop.echo(1)", &[]),
    ];
    for (source, sent) in cases {
        let (shop, plain) = (Default::default(), Default::default());
        let ended = run_with(source, &shop).await;
        let expected = run_with(&format!("(0, eval)({source:?})"), &plain).await;

        assert_eq!(ended.outcome.is_ok(), expected.outcome.is_ok(), "{source}");
        assert_eq!(shop.arguments(), plain.arguments(), "{source}");
        let sent: Vec<_> = sent.iter().copied().map(Int32).collect();
        assert_eq!(shop.arguments(), sent, "{source}");
    }
}

#[tokio::test]
async fn a_script_that_fails_still_shows_its_variables() {
    let cases = [
        "const a = 1; throw 'no'; const b = 2",
        "const a = 1; await Promise.reject(5); let b = 2",
        "const a = 1; await new Promise(() => {}); let b = 2",
        "const a = 1; missing; var b = 2",
        "const a = 1; Promise.reject(5); a",
    ];
    for source in cases {
        let ended = run_script(source).await;
        assert!(ended.outcome.is_err(), "{source}");
        assert_eq!(ended.results, [("a".to_owned(), Int32(1))], "{source}");
    }
    let never_ran = run_script("const shop = 1; }").await;
    assert_eq!(never_ran.results, []);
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
    let ended = run_with("const rows = shop.orders.find({});\nrows", &shop).await;

    let rows = Value::Array((1..=3).map(row).collect());
    assert_eq!(ended.values(), [&rows]);
    let to_array = |shop: &Shop| shop.methods().iter().filter(|m| **m == "toArray").count();
    assert_eq!(to_array(&shop), 1);
}

/// Everything a script leaves has to fit into 64 MiB.
#[tokio::test]
async fn a_variable_at_the_end_is_shown_once() {
    let ended = run_script("const a = 1, b = 2; a").await;
    assert_eq!(ended.labels(), ["b", "a"]);
    let ended = run_script("let a = 1; a = undefined; a").await;
    assert_eq!(ended.labels(), [""; 0]);
    let ended = run_script("const a = 'x'.repeat(40 * 1024 * 1024); a").await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.labels(), ["a"]);
}

/// The jobs that wait run after the last expression.
#[tokio::test]
async fn a_variable_that_changed_after_the_end_is_shown_as_well() {
    let then = |change: &str| format!("Promise.resolve().then(() => {{ {change} }}); a");
    let ended = run_script(&format!("let a = 1; {}", then("a = 2"))).await;
    let expected = [2, 1].map(|value| ("a".to_owned(), Int32(value)));
    assert_eq!(ended.results, expected);
    let ended = run_script(&format!("const a = [1]; {}", then("a.push(2)"))).await;
    let both = Value::Array(vec![Int32(1), Int32(2)]);
    assert_eq!(ended.results, [("a".to_owned(), both)]);
}

#[tokio::test]
async fn a_failure_to_fetch_the_last_rows_points_at_the_expression() {
    let ended = run_script("const a = 1;\n  shop.broken()").await;

    let Err(ScriptError::Thrown { position, .. }) = ended.outcome else {
        panic!("expected the fetch to fail, got {:?}", ended.outcome);
    };
    let position = position.map(|position| (position.line, position.column));
    assert_eq!(position, Some((2, 3)));
    assert_eq!(ended.results, [("a".to_owned(), Int32(1))]);
}

#[tokio::test]
async fn a_result_from_the_host_has_the_same_depth_limit() {
    for (levels, is_whole) in [(100, true), (101, false), (5_000, false)] {
        let ended = run_script(&format!("shop.deep({levels})")).await;
        let made = format!("let deep = []; for (let i = 1; i < {levels}; i++) deep = [deep]; deep");
        let shown = run_script(&made).await;

        assert_eq!(ended.outcome, Ok(()), "{levels}");
        assert_eq!(ended.values().last(), shown.values().last(), "{levels}");
        assert_eq!(*ended.values()[0] == nested(levels), is_whole, "{levels}");
    }
}

#[tokio::test]
async fn only_the_last_expression_fetches_rows() {
    for source in [
        "const rows = shop.orders.find({}); { a: 1 }",
        "const rows = shop.orders.find({}), a = 1",
        "const rows = shop.orders.find({})",
        "const rows = shop.orders.find({}); if (true) rows",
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
