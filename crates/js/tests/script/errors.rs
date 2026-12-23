use datawicket_js::{Position, ScriptError};

use crate::support::run_script;

#[tokio::test]
async fn an_error_points_at_the_users_source() {
    // The place is marked with `¶`, which is taken out before the script runs
    let cases = [
        "¶missing",
        "shop.echo(1); shop.echo(2); ¶missing.field",
        "const a = 1, b = 2; let c = 3; ¶missing",
        "'use strict'\nshop.echo(1)\n  ¶missing",
        "shop.echo('żółć 🦆'); ¶missing",
        "shop.echo(1)\r\nshop.echo(2)\r\n ¶missing",
        "shop.echo(1);\rshop.echo(2)\u{2028}¶missing",
        "function f() {\n  return ¶missing;\n}\nf()",
        "const f = () => {\n  throw new ¶Error('no');\n};\nshop.echo(1);\nf();",
        "shop¶.fail()",
        "shop\n  .¶fail()",
        "shop.send({ a: ¶undefined })",
        "¶ObjectId('no')",
        "(async () => {\n  ¶missing\n})()",
        "await (async () => {\n  ¶missing\n})()",
        "queueMicrotask(() => ¶missing)",
        // Not valid JavaScript
        "shop.echo(1)\nshop.echo(2) ¶shop.echo(3)",
        "const a = 1;\nconst ¶= 2;",
        "'żółć'; const b = ¶;",
        "shop.echo(1;",
        "{",
    ];
    for marked in cases {
        let source = marked.replace('¶', "");
        let ended = run_script(&source).await;
        let Err(ScriptError::Thrown { position, .. }) = ended.outcome else {
            panic!("{source:?} gave {:?}", ended.outcome);
        };
        let position = position.unwrap_or_else(|| panic!("{source:?} has no position"));
        if let Some(offset) = marked.find('¶') {
            assert_eq!(position, at(&source, offset), "{source:?}");
        }
    }
}

fn at(source: &str, offset: usize) -> Position {
    let before = source[..offset].replace("\r\n", "\n");
    let lines: Vec<&str> = before.split(['\n', '\r', '\u{2028}']).collect();
    Position {
        line: lines.len(),
        column: lines[lines.len() - 1].chars().count() + 1,
        offset,
    }
}

#[tokio::test]
async fn nothing_runs_when_a_script_is_not_valid() {
    for source in [
        "shop.echo(1); let = = 1",
        "shop.echo(1); let a; let a",
        "print(1); }",
    ] {
        let shop = Default::default();
        let ended = crate::support::run_with(source, &shop).await;
        assert!(
            matches!(ended.outcome, Err(ScriptError::Thrown { .. })),
            "{source}"
        );
        assert_eq!(shop.methods(), [""; 0], "{source}");
        assert!(ended.prints.is_empty(), "{source}");
    }
}

#[tokio::test]
async fn statements_that_cannot_be_told_apart_do_not_run() {
    for source in [
        "shop.echo(1); let\nx = 1",
        "shop.echo(1); () => {}\n(shop.echo(2))",
    ] {
        let shop = Default::default();
        let ended = crate::support::run_with(source, &shop).await;
        assert_eq!(
            ended.outcome,
            Err(ScriptError::UnclearStatements),
            "{source}"
        );
        assert_eq!(shop.methods(), [""; 0], "{source}");
    }
}

#[tokio::test]
async fn what_was_thrown_is_reported() {
    let cases = [
        ("throw new TypeError('no')", "TypeError: no"),
        ("throw 'text'", "text"),
        ("throw { code: 5 }", "{ code: 5 }"),
        ("throw undefined", "undefined"),
        (
            "class Odd extends Error { name = 'Odd' }; throw new Odd('one')",
            "Odd: one",
        ),
        (
            "const e = new Error('a'); e.toString = () => 'lie'; throw e",
            "Error: a",
        ),
        ("Promise.reject(5)", "5"),
        ("queueMicrotask(() => { throw 5 })", "5"),
        ("await Promise.reject(5)", "5"),
        ("try { throw 1 } finally { throw 2 }", "2"),
    ];
    for (source, message) in cases {
        assert_eq!(run_script(source).await.thrown(), message, "{source}");
    }
    let long = run_script("throw 'x'.repeat(1e6)").await;
    assert_eq!(long.thrown().chars().count(), 2_000);
}

#[tokio::test]
async fn a_rejection_that_is_handled_later_is_not_an_error() {
    let source = "const failed = Promise.reject(5); await 0; failed.catch(print); await 0;";
    let ended = run_script(source).await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.prints, ["5"]);
}

#[tokio::test]
async fn a_promise_that_never_settles_ends_the_script() {
    let ended = run_script("print(1); await new Promise(() => {}); print(2)").await;
    assert_eq!(ended.outcome, Err(ScriptError::NeverSettles));
    assert_eq!(ended.prints, ["1"]);
}
