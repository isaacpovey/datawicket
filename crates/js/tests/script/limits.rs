use std::{sync::Arc, time::Duration};

use datawicket_core::value::Value;
use datawicket_js::{SOURCE_LIMIT_BYTES, ScriptError, ScriptEvent, ScriptRequest, run};
use tokio::{
    sync::mpsc::Receiver,
    time::{Instant, sleep, timeout},
};

use crate::support::{Shop, TIME_LIMIT, collect, next, prints, request, run_script, run_with};

const PROMPTLY: Duration = Duration::from_millis(200);

/// Each prints once and then never ends by itself, or only after some seconds, so that a
/// broken limit fails the test and does not hang the machine.
const ENDLESS: &[&str] = &[
    "print(1); while (Date.now() < end) {}",
    "print(1); for (;;) { try { while (Date.now() < end) {} break } catch {} finally { while (Date.now() < end) {} } }",
    "print(1); while (Date.now() < end) { try { shop.echo(1) } catch {} }",
    "print(1); shop.wait()",
    "print(1); while (Date.now() < end) { try { shop.wait() } catch {} finally { try { shop.wait() } catch {} } }",
    "print(1); shop.orders.find({}).forEach(() => { while (Date.now() < end) {} })",
    "print(1); [3, 2, 1].sort(() => { while (Date.now() < end) {} })",
    "print(1); ({ get a() { while (Date.now() < end) {} } }).a",
    "print(1); shop.send({ get a() { while (Date.now() < end) {} } })",
    "print(1); while (Date.now() < end) await 0",
    "print(1); const spin = () => Date.now() < end && Promise.resolve().then(spin); spin(); await new Promise(() => {})",
    "print(1); /^(a+)+$/.test('a'.repeat(30) + 'b')",
];

fn start(source: &str, shop: &Arc<Shop>) -> ScriptRequest {
    request(&format!("const end = Date.now() + 5000; {source}"), shop)
}

async fn until_printed(events: &mut Receiver<ScriptEvent>) {
    loop {
        match next(events).await {
            Some(ScriptEvent::Print(_)) => break,
            Some(ScriptEvent::Result { .. } | ScriptEvent::MoreItems(_)) => {}
            ended => panic!("the script ended before it printed: {ended:?}"),
        }
    }
    // So that the script is well inside what it does after printing
    sleep(Duration::from_millis(20)).await;
}

/// The host has to be able to close a connection once a script is stopped.
async fn is_let_go(shop: &Arc<Shop>) -> bool {
    let let_go = async {
        while Arc::strong_count(shop) > 1 {
            sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(PROMPTLY, let_go).await.is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_ends_any_script_promptly() {
    for source in ENDLESS {
        let shop = Arc::default();
        let request = start(source, &shop);
        let cancel = request.cancel.clone();
        let mut events = run(request);
        until_printed(&mut events).await;

        let cancelled = Instant::now();
        cancel.cancel();
        let ended = collect(events).await;

        assert_eq!(ended.outcome, Err(ScriptError::Cancelled), "{source}");
        assert!(cancelled.elapsed() < PROMPTLY, "{source}");
        assert!(is_let_go(&shop).await, "{source}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_reader_ends_the_script() {
    for source in ENDLESS {
        let shop = Arc::default();
        let mut events = run(start(source, &shop));
        until_printed(&mut events).await;

        drop(events);
        assert!(is_let_go(&shop).await, "{source}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_ends_at_its_time_limit() {
    let time_limit = Duration::from_millis(100);
    for source in ENDLESS {
        let shop = Arc::default();
        let mut request = start(source, &shop);
        request.time_limit = time_limit;
        let started = Instant::now();
        let ended = collect(run(request)).await;

        assert_eq!(
            ended.outcome,
            Err(ScriptError::TimedOut(time_limit)),
            "{source}"
        );
        assert!(started.elapsed() < time_limit + PROMPTLY, "{source}");
        assert!(is_let_go(&shop).await, "{source}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_call_that_blocks_its_thread_does_not_hold_back_the_time_limit() {
    let shop = Arc::default();
    let mut request = request("shop.block()", &shop);
    request.time_limit = Duration::from_secs(1);
    let started = Instant::now();
    let ended = collect(run(request)).await;

    let timed_out = ScriptError::TimedOut(Duration::from_secs(1));
    assert_eq!(ended.outcome, Err(timed_out));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(shop.methods(), ["block"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_drops_the_host_call_and_starts_no_other() {
    let shop = Arc::<Shop>::default();
    let source = "try { print(1); shop.wait() } catch { shop.echo(1) } finally { shop.echo(2) }";
    let request = start(source, &shop);
    let cancel = request.cancel.clone();
    let mut events = run(request);
    until_printed(&mut events).await;
    cancel.cancel();
    collect(events).await;

    assert!(is_let_go(&shop).await);
    assert_eq!(shop.abandoned(), 1);
    assert_eq!(shop.methods(), ["wait"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_cancelled_before_it_starts_calls_nothing() {
    let shop = Arc::<Shop>::default();
    let request = start("shop.echo(1)", &shop);
    request.cancel.cancel();
    let ended = collect(run(request)).await;

    assert_eq!(ended.outcome, Err(ScriptError::Cancelled));
    assert_eq!(ended.results, []);
    assert_eq!(shop.methods(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_stops_reading_does_not_keep_the_script_alive() {
    let shop = Arc::<Shop>::default();
    let request = start("while (Date.now() < end) print(1)", &shop);
    let cancel = request.cancel.clone();
    let mut events = run(request);
    until_printed(&mut events).await;
    sleep(Duration::from_millis(50)).await;
    cancel.cancel();

    assert!(is_let_go(&shop).await);
    assert_eq!(collect(events).await.outcome, Err(ScriptError::Cancelled));
}

/// QuickJS cannot be interrupted inside this search.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_built_in_holds_back_neither_the_stream_nor_the_host() {
    let shop = Arc::<Shop>::default();
    let source = "print(1);
        const orders = shop.orders, rows = [...orders.find({})], echo = shop.echo;
        'a'.repeat(400000).indexOf('a'.repeat(200000) + 'b');
        shop.wait()";
    let request = start(source, &shop);
    let cancel = request.cancel.clone();
    let mut events = run(request);
    until_printed(&mut events).await;

    let cancelled = Instant::now();
    cancel.cancel();
    assert_eq!(collect(events).await.outcome, Err(ScriptError::Cancelled));
    assert!(cancelled.elapsed() < PROMPTLY);
    assert!(is_let_go(&shop).await);
    assert!(!shop.methods().contains(&"wait"));
}

/// Each would take between 128 and 512 MiB if nothing stopped it.
#[tokio::test(flavor = "multi_thread")]
async fn an_allocation_bomb_ends_the_script_and_not_the_app() {
    let bombs = [
        "const kept = []; for (let i = 0; i < 16; i++) kept.push(new ArrayBuffer(2 ** 24))",
        "const kept = []; for (let i = 0; i < 16; i++) kept.push(new SharedArrayBuffer(2 ** 24))",
        "const kept = new ArrayBuffer(8, { maxByteLength: 2 ** 28 }); kept.resize(2 ** 28)",
        "const kept = []; for (let i = 0; i < 2 ** 24; i++) kept.push(i)",
        "const kept = []; for (let i = 0; i < 2 ** 21; i++) kept.push({ i })",
        "let kept = 'x'; while (kept.length < 2 ** 28) kept += kept; kept = kept.split('')",
        "const kept = new Array(2 ** 24).fill(0)",
        "const kept = new Map(); for (let i = 0; i < 2 ** 22; i++) kept.set(i, i)",
    ];
    for source in bombs {
        let ended = run_script(source).await;
        assert_eq!(ended.outcome, Err(ScriptError::OutOfMemory), "{source}");
        assert!(ended.prints.is_empty(), "{source}");
    }
    assert_eq!(prints("print('still here')").await, ["still here"]);
}

/// The contents of these are kept outside QuickJS, where its own limit does not count them.
#[tokio::test(flavor = "multi_thread")]
async fn value_objects_count_towards_the_memory_limit() {
    let make_many = |make: &str, keep: &str| {
        format!(
            "const text = '1'.repeat(2 ** 22); const kept = [];
            for (let i = 0; i < 25; i++) {{ kept.push({make}); {keep} }}"
        )
    };
    for make in [
        "BinData(0, text)",
        "shop.echo(BinData(0, text))",
        "NumberDecimal(text)",
    ] {
        let kept = run_script(&make_many(make, "")).await;
        assert_eq!(kept.outcome, Err(ScriptError::OutOfMemory), "{make}");
    }
    let released = run_script(&make_many("BinData(0, text)", "kept.pop()")).await;
    assert_eq!(released.outcome, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn deep_recursion_ends_the_script_and_not_the_app() {
    let sources = [
        "const dive = () => dive() + 1; dive()",
        "const dive = () => [1].map(dive); dive()",
        "const dive = () => shop.send({ get a() { return dive() } }); dive()",
        "const dive = () => shop.orders.find({}).forEach(dive); dive()",
        "let a = []; for (let i = 0; i < 1e5; i++) a = [a]; JSON.stringify(a)",
        "new Function('return ' + '('.repeat(1e5) + ')'.repeat(1e5))",
    ];
    for source in sources {
        let ended = run_script(source).await;
        assert!(
            matches!(ended.outcome, Err(ScriptError::Thrown { .. })),
            "{source} gave {:?}",
            ended.outcome
        );
    }
    let nested = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
    assert!(run_script(&nested).await.outcome.is_err());
}

/// One small value in QuickJS can be copied out many times over.
#[tokio::test(flavor = "multi_thread")]
async fn repeated_references_cannot_grow_without_limit() {
    // Taken from an array, so that `many` is not shown as a variable
    let setup = "const [many] = [Array(100).fill('x'.repeat(2 ** 22))];";
    for shown in [
        "print(many)",
        "print(...many)",
        "many",
        "print(['\\u0001'.repeat(2 ** 24)])",
    ] {
        let ended = run_script(&format!("{setup} {shown}")).await;
        assert_eq!(ended.outcome, Err(ScriptError::TooMuchOutput), "{shown}");
        assert!(ended.prints.is_empty(), "{shown}");
    }
}

/// `many` is 60 MiB once it is copied out, but only 2 MiB inside QuickJS.
#[tokio::test(flavor = "multi_thread")]
async fn the_arguments_of_calls_in_progress_share_one_limit() {
    let source = "{
        const many = Array(30).fill('x'.repeat(2 ** 21)), text = 'x'.repeat(2 ** 23);
        const attempt = (name, call) => {
            try { call(); print(name) } catch (e) { print(name, e.name) }
        };
        attempt('twice', () => shop.send([many, many]));
        attempt('outer', () => shop.send({
            many,
            get inner() { attempt('inner', () => shop.send(many)); return 1 },
        }));
        attempt('id', () => shop.send({ many, get id() { return ObjectId(text) } }));
        attempt('name', () => shop.send({ many, get id() { return shop[text] } }));
        attempt('next', () => shop.send(many));
    }";
    let shop = Default::default();
    let ended = run_with(source, &shop).await;

    assert_eq!(ended.outcome, Ok(()), "after {:?}", ended.prints);
    assert_eq!(
        ended.prints,
        [
            "twice RangeError",
            "inner RangeError",
            "outer",
            "id RangeError",
            "name RangeError",
            "next"
        ]
    );
    assert_eq!(shop.methods(), ["send", "send"]);
}

/// The text alone stays below the limit, so this also needs each event to count.
#[tokio::test(flavor = "multi_thread")]
async fn many_small_prints_count_towards_the_output_limit() {
    let mut events = run(request(
        "const text = 'x'.repeat(100); for (let i = 0; i < 2 ** 19; i++) print(text)",
        &Arc::default(),
    ));
    let outcome = loop {
        match next(&mut events).await {
            Some(ScriptEvent::Finished(outcome)) => break outcome,
            Some(
                ScriptEvent::Print(_) | ScriptEvent::Result { .. } | ScriptEvent::MoreItems(_),
            ) => {}
            None => panic!("the last event is missing"),
        }
    };
    assert_eq!(outcome, Err(ScriptError::TooMuchOutput));
}

/// Nothing piles up, so there is no limit on what goes through.
#[tokio::test]
async fn a_result_in_parts_waits_for_its_reader() {
    let shop = Arc::default();
    let mut events = run(request("print(1); shop.stream(12)", &shop));
    let parts = || shop.methods().iter().filter(|it| **it == "part").count();
    until(|| parts() > 0).await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(parts(), 1, "nobody has read what was printed");
    assert_eq!(
        next(&mut events).await,
        Some(ScriptEvent::Print("1".to_owned()))
    );
    until(|| parts() == 2).await;

    let ended = collect(events).await;
    assert_eq!(ended.outcome, Ok(()));
    let [(_, Value::Array(items))] = ended.results.as_slice() else {
        panic!("one list was shown in parts");
    };
    assert_eq!(items.len(), 12);
}

async fn until(is_true: impl Fn() -> bool) {
    let waited = async {
        while !is_true() {
            sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(TIME_LIMIT, waited).await.unwrap();
}

#[tokio::test]
async fn a_source_that_is_too_long_does_not_run() {
    let at_limit = format!("print(1);{}", " ".repeat(SOURCE_LIMIT_BYTES - 9));
    assert_eq!(prints(&at_limit).await, ["1"]);
    let ended = run_script(&format!("{at_limit} ")).await;
    assert_eq!(ended.outcome, Err(ScriptError::SourceTooLong));
    assert!(ended.prints.is_empty());
}

#[tokio::test]
async fn a_blocking_wait_is_refused() {
    let source = "try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5000) }
        catch (e) { print(e.name) }";
    assert_eq!(prints(source).await, ["TypeError"]);
}
