//! On its own so that no other test slows it down.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use datawicket_js::{
    Global, HostCall, HostClass, HostError, HostObject, Method, Reply, ScriptEvent, ScriptRequest,
    run,
};
use tokio_util::sync::CancellationToken;

static COUNTER: HostClass = HostClass {
    name: "Counter",
    methods: &[Method {
        name: "count",
        parameters: &["value"],
    }],
    member: None,
    next_item: None,
    result: None,
};

#[derive(Default)]
struct Counter(AtomicUsize);

#[async_trait]
impl HostObject for Counter {
    fn class(&self) -> &'static HostClass {
        &COUNTER
    }

    async fn call(&self, _call: HostCall) -> Result<Reply, HostError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(Reply::Undefined)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_thousand_host_calls_take_seconds_at_most() {
    let counter = Arc::<Counter>::default();
    let started = Instant::now();
    let mut events = run(ScriptRequest {
        source: "for (let i = 0; i < 10000; i++) count({ _id: i })".to_owned(),
        globals: vec![Global::Functions(counter.clone())],
        time_limit: Duration::from_secs(10),
        cancel: CancellationToken::new(),
    });
    let ended = events.recv().await;
    let took = started.elapsed();

    assert_eq!(ended, Some(ScriptEvent::Finished(Ok(()))));
    assert_eq!(counter.0.load(Ordering::Relaxed), 10_000);
    // Ten times a debug build on an idle Mac, because this also runs on busy machines
    assert!(took < Duration::from_secs(5), "took {took:?}");
}
