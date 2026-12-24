//! On its own because this test leaves no room for other scripts.

use std::time::Duration;

use datawicket_js::{ScriptError, ScriptEvent, ScriptRequest, run};
use tokio::sync::mpsc::Receiver;
use tokio_util::sync::CancellationToken;

/// Far more than may run at once.
const MANY: usize = 100;

struct Running {
    cancel: CancellationToken,
    events: Receiver<ScriptEvent>,
}

impl Running {
    /// Prints, then runs for some seconds, so that broken limits fail the test and do not
    /// hang the machine.
    fn start() -> Self {
        let cancel = CancellationToken::new();
        let events = run(ScriptRequest {
            source: "print(1); for (const end = Date.now() + 10000; Date.now() < end;) {}"
                .to_owned(),
            globals: Vec::new(),
            time_limit: Duration::from_secs(20),
            cancel: cancel.clone(),
        });
        Self { cancel, events }
    }

    async fn stop(mut self) {
        self.cancel.cancel();
        while self.events.recv().await.is_some() {}
    }
}

/// A program that outlived its script would still count, and the later runs would be refused.
#[tokio::test(flavor = "multi_thread")]
async fn scripts_are_limited_and_no_longer_count_once_they_end() {
    let printed = Some(ScriptEvent::Print("1".to_owned()));
    let mut running = Vec::new();
    let refused = loop {
        let mut script = Running::start();
        let first = script.events.recv().await;
        if first != printed {
            break first;
        }
        running.push(script);
        assert!(running.len() < MANY);
    };
    let too_many = ScriptEvent::Finished(Err(ScriptError::TooManyScripts));
    assert_eq!(refused, Some(too_many));
    assert_eq!(running.len(), 32);

    for script in running {
        script.stop().await;
    }
    for _ in 0..MANY {
        let mut script = Running::start();
        assert_eq!(script.events.recv().await, printed);
        script.stop().await;
    }
}
