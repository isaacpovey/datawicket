use std::{sync::Arc, time::Duration};

use datawicket_js::{SOURCE_LIMIT_BYTES, ScriptError, ScriptEvent, ScriptRequest, run};
use tokio::{
    sync::mpsc::Receiver,
    time::{Instant, sleep, timeout},
};

use crate::support::{Shop, collect, next, prints, request, run_script, run_with};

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
    while !matches!(next(events).await, Some(ScriptEvent::Print(_))) {}
    // So that the script is well inside what it does after printing
    sleep(Duration::from_millis(20)).await;
}

/// The thread holds on to the shop until it ends.
async fn until_thread_ends(shop: &Arc<Shop>, limit: Duration) -> bool {
    let ended = async {
        while Arc::strong_count(shop) > 1 {
            sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(limit, ended).await.is_ok()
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
        assert!(until_thread_ends(&shop, PROMPTLY).await, "{source}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_reader_ends_the_thread() {
    for source in ENDLESS {
        let shop = Arc::default();
        let mut events = run(start(source, &shop));
        until_printed(&mut events).await;

        drop(events);
        assert!(until_thread_ends(&shop, PROMPTLY).await, "{source}");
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
        assert!(until_thread_ends(&shop, PROMPTLY).await, "{source}");
    }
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

    assert!(until_thread_ends(&shop, PROMPTLY).await);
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

    assert!(until_thread_ends(&shop, PROMPTLY).await);
    assert_eq!(collect(events).await.outcome, Err(ScriptError::Cancelled));
}

/// QuickJS cannot be interrupted inside this search, so only the stream ends on time.
#[tokio::test(flavor = "multi_thread")]
async fn the_stream_ends_even_when_a_built_in_does_not() {
    let shop = Arc::<Shop>::default();
    let source = "print(1);
        'a'.repeat(400000).indexOf('a'.repeat(200000) + 'b');
        shop.echo(1)";
    let request = start(source, &shop);
    let cancel = request.cancel.clone();
    let mut events = run(request);
    until_printed(&mut events).await;

    let cancelled = Instant::now();
    cancel.cancel();
    assert_eq!(collect(events).await.outcome, Err(ScriptError::Cancelled));
    assert!(cancelled.elapsed() < PROMPTLY);
    assert!(until_thread_ends(&shop, Duration::from_secs(20)).await);
    assert_eq!(shop.methods(), [""; 0]);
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
        "try { const kept = []; for (let i = 0; i < 2 ** 24; i++) kept.push(i) } catch { print('caught') }",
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
    let setup = "const text = 'x'.repeat(2 ** 22); const many = Array(100).fill(text);";
    let shop = Default::default();
    let sent = format!("{setup} try {{ shop.send(many) }} catch (e) {{ print(e.name) }} 0");
    let ended = run_with(&sent, &shop).await;
    assert_eq!(shop.methods(), [""; 0]);
    assert!(ended.prints.len() <= 1);

    for shown in ["print(many)", "print(...many)", "many"] {
        let ended = run_script(&format!("{setup} {shown}")).await;
        assert_eq!(ended.outcome, Err(ScriptError::TooMuchOutput), "{shown}");
        assert!(ended.prints.is_empty(), "{shown}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_small_prints_count_towards_the_output_limit() {
    let mut events = run(request(
        "for (let i = 0; i < 2 ** 21; i++) print('')",
        &Arc::default(),
    ));
    let outcome = loop {
        if let Some(ScriptEvent::Finished(outcome)) = next(&mut events).await {
            break outcome;
        }
    };
    assert_eq!(outcome, Err(ScriptError::TooMuchOutput));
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

#[tokio::test(flavor = "multi_thread")]
async fn ten_thousand_host_calls_take_under_a_second() {
    let shop = Arc::<Shop>::default();
    let source = "for (let i = 0; i < 10000; i++) shop.echo({ _id: i })";
    let started = Instant::now();
    let ended = run_with(source, &shop).await;
    let took = started.elapsed();

    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(shop.methods().len(), 10_000);
    assert!(took < Duration::from_secs(1), "took {took:?}");
}
