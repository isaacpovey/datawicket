use datawicket_js::ScriptError;

use crate::support::{Shop, run_with};

const FIRST: &[&str] = &[
    "const kept = shop.orders",
    "shop.echo(1)",
    "let n = 1, m = n",
    "if (true) shop.echo(1)",
    "for (const n of [1]) n",
    "function f() {}",
    "do shop.echo(1); while (false)",
    "'text'",
    "let n = shop <!-- note; (1)",
];

const BETWEEN: &[&str] = &[
    "\n",
    "\r",
    "\r\n",
    "\u{2028}",
    "\u{2029}",
    "\n\u{a0}",
    "\n\u{feff}",
    "\n\u{1680}",
    "\n\u{2003}",
    "\n\u{3000}",
    "\n\u{2028}",
    "\n\u{2029}",
    "\n--> note\n",
    "\n/* a */ /* b */ --> note\n",
    " /*\n*/ --> note\n",
    "\n<!-- note\n",
    " <!-- note\r",
    " // note\u{2028}",
    " // note\r",
    "\n// note\u{2029}",
    " --> note\n",
    ";\n",
];

const NEXT: &[&str] = &[
    "['ec' + 'ho'](2)",
    "(shop.echo(2))",
    "`${shop.echo(2)}`",
    "+shop.echo(2)",
    "-shop.echo(2)",
    "/2/g",
    "* 2",
    ".5",
    ".name()",
    "?.name()",
    "in shop.echo({})",
    "instanceof shop.echo(Object)",
    "= shop.echo(2)",
    "=> shop.echo(2)",
    ", shop.echo(2)",
    "!shop.echo(2)",
    "!= shop.echo(2)",
    "shop.echo(2)",
    "index = shop.echo(2)",
];

/// `eval` takes the source as it is, so it shows what the script means.
#[tokio::test(flavor = "multi_thread")]
async fn reporting_results_never_changes_what_a_script_does() {
    let mut compared = 0;
    for (first, between, next) in combinations() {
        let source = format!("{first}{between}{next}; shop.echo(3)");
        let (reported, plain) = (Shop::default().into(), Shop::default().into());
        let ended = run_with(&source, &reported).await;
        if ended.outcome == Err(ScriptError::UnclearStatements) {
            assert_eq!(reported.methods(), [""; 0], "{source:?}");
            continue;
        }
        let expected = run_with(&format!("(0, eval)({source:?})"), &plain).await;
        assert_eq!(
            ended.outcome.is_ok(),
            expected.outcome.is_ok(),
            "{source:?}"
        );
        assert_eq!(
            *reported.calls.lock().unwrap(),
            *plain.calls.lock().unwrap(),
            "{source:?}"
        );
        compared += 1;
    }
    assert!(compared > 1_500, "only {compared} scripts ran");
}

fn combinations() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    FIRST.iter().flat_map(|first| {
        BETWEEN
            .iter()
            .flat_map(move |between| NEXT.iter().map(move |next| (*first, *between, *next)))
    })
}

#[tokio::test]
async fn a_continuation_that_is_easy_to_miss_is_refused() {
    let gaps = [
        "\n\u{a0}",
        "\n\u{feff}",
        "\n\u{1680}",
        "\n\u{2003}",
        "\n\u{3000}",
        "\n--> note\n",
    ];
    for gap in gaps {
        let shop = Default::default();
        let source = format!("const target = shop{gap}['ord' + 'ers']; target.remove({{}})");
        let ended = run_with(&source, &shop).await;
        assert_eq!(
            ended.outcome,
            Err(ScriptError::UnclearStatements),
            "{source:?}"
        );
        assert_eq!(shop.methods(), [""; 0], "{source:?}");
    }
}

#[tokio::test]
async fn unusual_white_space_between_statements_is_fine() {
    for gap in ["\n\u{a0}", "\u{2028}\u{feff}", " // a\n", "\n--> a\n"] {
        let shop = Default::default();
        let source = format!("const a = shop.echo(1){gap}shop.echo(a); shop.echo(3)");
        let ended = run_with(&source, &shop).await;
        assert_eq!(ended.outcome, Ok(()), "{source:?}");
        assert_eq!(ended.results.len(), 3, "{source:?}");
    }
}
